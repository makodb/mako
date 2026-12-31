//! Recovery regressions over the current protocol index and native RocksDB
//! application contract. No historical row encoding participates in these tests.
use super::{Change, Index};
use crate::{redo::Row, storage::engine, wire::Result};
use mako_storage_api::{LogPosition, PersistentApplication};
use std::{path::Path, sync::Arc};
use sto_core::clock::distributed::CommitTime;
use sto_core::clock::distributed::DistributedTerm;
use sto_core::clock::MakoTimestamp;
use sto_core::protocol::journal::{
    self, Entry, Member, Outcome, Record, Transaction, TransactionId,
};
use sto_rocksdb::Position;
mod sessions;

struct Fixture {
    application: Arc<dyn PersistentApplication>,
    identity: Vec<u8>,
}
fn external(p: Position) -> LogPosition {
    LogPosition {
        index: p.index,
        term: p.term,
    }
}
fn internal(p: Position) -> super::Position {
    super::Position {
        index: p.index,
        term: p.term,
    }
}
impl Fixture {
    fn open(path: &Path, group: u64, durable: bool, identity: &[u8]) -> Result<Self> {
        let application = mako_storage_rocksdb::backing(path, group, durable).map_err(engine)?;
        application.bind_identity(identity).map_err(engine)?;
        Ok(Self {
            application,
            identity: identity.to_vec(),
        })
    }
    fn index(&self) -> Result<Index> {
        self.index_for(0)
    }
    fn index_for(&self, owner: u32) -> Result<Index> {
        Index::from_metadata(
            self.application.metadata().map_err(engine)?,
            self.application.position().map_err(engine)?,
            owner,
            true,
            true,
        )
    }
    fn save(&self, change: Change) -> Result<Vec<Row>> {
        if change.duplicate {
            return Ok(Vec::new());
        }
        self.application
            .ensure_tables(&change.table_ids())
            .map_err(engine)?;
        self.application
            .apply(
                change.position.into(),
                change.fingerprint(),
                &change.rows,
                &change.metadata()?,
            )
            .map_err(engine)?;
        Ok(change.rows)
    }
    fn receipt(&self, p: Position, data: Option<&[u8]>) -> Result<[u8; 32]> {
        self.index()?.ordered_fingerprint(
            internal(p),
            internal(p).into(),
            raft_host::OrderedEntry::local(data),
        )
    }
    fn advance(&self, p: Position) -> Result<()> {
        self.save(self.index()?.no_op(internal(p), self.receipt(p, None)?)?)
            .map(|_| ())
    }
    fn apply(&self, p: Position, bytes: &[u8], rows: &[Row]) -> Result<Vec<Row>> {
        // Production command bytes include the row effects. Encode the fixture
        // payload too, so a changed effect cannot reuse the original identity.
        let source = crate::wire::encode(&(bytes, rows))?;
        let mut change = self
            .index()?
            .next(internal(p), self.receipt(p, Some(&source))?)?;
        if !change.duplicate {
            change.rows = rows.to_vec();
        }
        self.save(change)
    }
    fn apply_journal(
        &self,
        p: Position,
        bytes: &[u8],
        owner: u32,
        record: &Record,
    ) -> Result<(Vec<Row>, Entry)> {
        let source = crate::wire::encode(&(bytes, record))?;
        let index = self.index_for(owner)?;
        let fingerprint = index.ordered_fingerprint(
            internal(p),
            internal(p).into(),
            raft_host::OrderedEntry::local(Some(&source)),
        )?;
        let rows = self.save(index.journal(
            internal(p),
            fingerprint,
            owner,
            true,
            record,
            Default::default(),
        )?)?;
        let entry = self
            .index_for(owner)?
            .transactions
            .remove(&record.transaction().id)
            .unwrap();
        Ok((rows, entry))
    }
    fn transaction(&self, id: TransactionId) -> Result<Option<Entry>> {
        Ok(self.index()?.transactions.remove(&id))
    }
    fn transactions(&self) -> Result<Vec<Entry>> {
        Ok(self.index()?.transactions.into_values().collect())
    }
    fn position(&self) -> Result<Position> {
        let p = self.application.position().map_err(engine)?;
        Ok(Position {
            index: p.index,
            term: p.term,
        })
    }
    fn visit(&self, mut visitor: impl FnMut(Row) -> Result<()>) -> Result<()> {
        for id in self.application.table_ids().map_err(engine)? {
            let table = u16::try_from(id).unwrap();
            let mut after = None;
            loop {
                let page = self
                    .application
                    .page(table, after.as_deref(), 256)
                    .map_err(engine)?;
                assert!(page.end || !page.rows.is_empty());
                for r in page.rows {
                    after = Some(r.key.clone());
                    visitor(Row {
                        table,
                        key: r.key,
                        value: r.value,
                        commit_time: r.commit_time,
                    })?;
                }
                if page.end {
                    break;
                }
            }
        }
        Ok(())
    }
    fn create_checkpoint(&self, path: &Path, p: Position) -> Result<()> {
        self.application
            .create_checkpoint(path, external(p))
            .map_err(engine)
    }
    fn validate_checkpoint(&self, path: &Path, p: Position) -> Result<()> {
        let (p, metadata, mark) = self
            .application
            .checkpoint_metadata(path, external(p), &self.identity)
            .map_err(engine)?;
        Index::from_metadata(metadata, p, 0, true, true)?.check_history(mark)
    }
    fn publish_checkpoint(&self, path: &Path, p: Position) -> Result<()> {
        self.validate_checkpoint(path, p)?;
        self.application
            .publish_checkpoint(path, external(p))
            .map_err(engine)
    }
}

pub(crate) fn transaction() -> Transaction {
    Transaction {
        version: journal::VERSION,
        id: TransactionId {
            coordinator: 0,
            worker: 0,
            incarnation: 19,
            attempt: 1,
            token: [0; 2],
        },
        commit_time: CommitTime::new(
            MakoTimestamp::new(40, 0, 1).unwrap(),
            DistributedTerm::new(0).unwrap(),
        ),
        durable: true,
        members: vec![Member {
            owner: 0,
            endpoints: vec!["shard-0".into()],
            lease: 20,
        }],
    }
}

pub(crate) fn commit_records(tx: &Transaction, write: Row) -> [Record; 4] {
    [
        Record::Begin(tx.clone()),
        Record::Prepare {
            transaction: tx.clone(),
            rows: vec![write],
            receipt: None,
        },
        Record::Decide {
            transaction: tx.clone(),
            outcome: Outcome::Commit,
        },
        Record::Complete {
            transaction: tx.clone(),
            outcome: Outcome::Commit,
        },
    ]
}

#[cfg(feature = "test-hooks")]
#[test]
fn reopen_both_sides_of_each_participant_batch_and_retry_the_same_position() {
    use sto_rocksdb::ApplyFault;
    let root = tempfile::tempdir().unwrap();
    let mut tx = transaction();
    tx.members.push(Member {
        owner: 1,
        endpoints: vec!["shard-1".into()],
        lease: 21,
    });
    let write = row(1, b"key", Some(b"value"), tx.commit_time);
    let [begin, prepare, decide, complete] = commit_records(&tx, write.clone());
    for (owner, step, record) in [
        (0, 1, begin),
        (0, 2, prepare.clone()),
        (1, 1, prepare.clone()),
        (0, 3, decide),
        (0, 4, complete.clone()),
        (1, 2, complete),
    ] {
        let open = || {
            let db = mako_storage_rocksdb::database(
                root.path().join(format!("owner-{owner}")),
                u64::from(owner),
                true,
            )
            .unwrap();
            let native = mako_storage_rocksdb::native_database(&db).unwrap();
            let application = db.persistent().unwrap();
            let identity = b"atomic journal".to_vec();
            application.bind_identity(&identity).unwrap();
            (
                Fixture {
                    application,
                    identity,
                },
                native,
            )
        };
        let (db, native) = open();
        let prior = db.index_for(owner).unwrap();
        native.inject_apply_fault(ApplyFault::BeforeBatch);
        assert!(db
            .apply_journal(position(step), b"command", owner, &record)
            .is_err());
        assert!(native.is_fenced());
        drop((db, native));

        let (db, native) = open();
        let restored = db.index_for(owner).unwrap();
        assert_eq!(restored.position, prior.position);
        assert_eq!(restored.transactions, prior.transactions);
        assert!(all(&db).is_empty());
        native.inject_apply_fault(ApplyFault::AfterBatch);
        assert!(db
            .apply_journal(position(step), b"command", owner, &record)
            .is_err());
        assert!(native.is_fenced());
        drop((db, native));

        let (db, _native) = open();
        assert_eq!(db.position().unwrap(), position(step));
        let saved = db
            .index_for(owner)
            .unwrap()
            .transactions
            .remove(&tx.id)
            .unwrap();
        journal::acknowledge(&record, &saved).unwrap();
        let (rows, duplicate) = db
            .apply_journal(position(step), b"command", owner, &record)
            .unwrap();
        assert!(rows.is_empty());
        assert_eq!(duplicate, saved);
        if matches!(record, Record::Complete { .. }) {
            assert_eq!(all(&db), vec![write.clone()]);
            let p = saved.participant.as_ref().unwrap();
            assert!(p.rows.is_none() && p.rows_digest.is_some());
            journal::acknowledge(&prepare, &saved).unwrap();
        } else {
            assert!(all(&db).is_empty());
            if !matches!(record, Record::Begin(_)) {
                assert!(saved.unresolved());
                assert_eq!(saved.participant.unwrap().rows, Some(vec![write.clone()]));
            }
        }
    }
}

#[test]
fn prepared_intent_survives_restart_without_becoming_a_committed_row() {
    let directory = tempfile::tempdir().unwrap();
    let transaction = transaction();
    let write = row(1, b"key", Some(b"value"), commit(40));
    let [begin, prepare, decide, complete] = commit_records(&transaction, write.clone());
    {
        let db = Fixture::open(directory.path(), 9, true, b"journal-schema").unwrap();
        db.advance(position(1)).unwrap();
        db.apply_journal(position(2), b"begin", 0, &begin).unwrap();
        let (rows, entry) = db
            .apply_journal(position(3), b"prepare", 0, &prepare)
            .unwrap();
        assert!(rows.is_empty() && all(&db).is_empty() && entry.unresolved());
        assert_eq!(entry.participant.unwrap().rows, Some(vec![write.clone()]));
    }
    {
        let db = Fixture::open(directory.path(), 9, true, b"journal-schema").unwrap();
        assert!(all(&db).is_empty());
        let entries = db.transactions().unwrap();
        assert_eq!(entries.len(), 1);
        assert!(entries[0].unresolved());
        assert_eq!(entries[0].decision, None);
        db.apply_journal(position(4), b"decision", 0, &decide)
            .unwrap();
        assert!(
            all(&db).is_empty(),
            "decision alone must not complete a participant"
        );
    }
    {
        let db = Fixture::open(directory.path(), 9, true, b"journal-schema").unwrap();
        assert_eq!(
            db.transaction(transaction.id).unwrap().unwrap().decision,
            Some(Outcome::Commit)
        );
        let (rows, entry) = db
            .apply_journal(position(5), b"complete", 0, &complete)
            .unwrap();
        assert_eq!(rows, vec![write.clone()]);
        assert_eq!(all(&db), vec![write.clone()]);
        assert!(!entry.unresolved());
        assert_eq!(entry.participant.unwrap().outcome, Some(Outcome::Commit));
        let abort = Record::Decide {
            transaction: transaction.clone(),
            outcome: Outcome::Abort,
        };
        let (rows, retained) = db
            .apply_journal(position(6), b"late abort", 0, &abort)
            .unwrap();
        assert!(rows.is_empty());
        assert_eq!(retained.decision, Some(Outcome::Commit));
        assert!(journal::acknowledge(&abort, &retained).is_err());
        assert_eq!(db.position().unwrap(), position(6));
        let mut malformed = transaction.clone();
        malformed.version += 1;
        assert_eq!(
            db.apply_journal(position(7), b"malformed", 0, &Record::Begin(malformed))
                .unwrap_err()
                .code,
            crate::wire::ErrorCode::Invalid
        );
        assert_eq!(
            db.position().unwrap(),
            position(6),
            "malformed input must not consume a position"
        );
        let mut reused = transaction.clone();
        reused.members[0].lease += 1;
        let reused = Record::Begin(reused);
        let (_, retained) = db
            .apply_journal(position(7), b"reused identity", 0, &reused)
            .unwrap();
        assert_eq!(retained.transaction, transaction);
        assert!(journal::acknowledge(&reused, &retained).is_err());
    }
    let db = Fixture::open(directory.path(), 9, true, b"journal-schema").unwrap();
    assert_eq!(all(&db), vec![write]);
    let (rows, entry) = db
        .apply_journal(position(5), b"complete", 0, &complete)
        .unwrap();
    assert!(rows.is_empty());
    assert_eq!(entry.decision, Some(Outcome::Commit));
    assert!(db
        .apply_journal(position(5), b"changed command", 0, &complete)
        .is_err());
    let p = entry.participant.as_ref().unwrap();
    assert!(p.rows.is_none() && p.rows_digest.is_some());
    let (rows, duplicate) = db
        .apply_journal(position(8), b"retry", 0, &prepare)
        .unwrap();
    assert!(rows.is_empty());
    assert_eq!(duplicate, entry);
    journal::acknowledge(&prepare, &duplicate).unwrap();
    let changed = Record::Prepare {
        transaction,
        rows: vec![row(1, b"key", None, commit(40))],
        receipt: None,
    };
    let (rows, retained) = db
        .apply_journal(position(9), b"changed retry", 0, &changed)
        .unwrap();
    assert!(rows.is_empty());
    assert_eq!(retained, entry);
    assert!(journal::acknowledge(&changed, &retained).is_err());
    assert_eq!(db.position().unwrap(), position(9));
}

#[test]
fn open_rejects_legacy_layout_and_invalid_journal_evidence() {
    let position = position(1);
    let index = Index {
        clock_floor: Some(transaction().commit_time.timestamp()),
        ..Default::default()
    };
    let p = internal(position);
    let fingerprint = index.ordered_fingerprint(p, p.into(), raft_host::OrderedEntry::local(None)).unwrap();
    let metadata = index.no_op(p, fingerprint).unwrap().metadata().unwrap();
    let restore = |data| Index::from_metadata(data, external(position), 0, true, true);
    restore(metadata.clone()).unwrap();
    assert!(restore(metadata[1..].to_vec()).is_err());
    let mut repeated_head = metadata.clone();
    repeated_head.push(metadata[0].clone());
    assert!(restore(repeated_head).is_err());
    let mut legacy = metadata.clone();
    legacy[0].1 = crate::wire::encode(&internal(position)).unwrap();
    assert!(restore(legacy).is_err());
    let mut before_sessions = metadata.clone();
    before_sessions[0].1 = crate::wire::encode(&(*b"TXNH", internal(position))).unwrap();
    assert!(restore(before_sessions).is_err());
    let mut unknown = metadata.clone();
    unknown[0].1 = crate::wire::encode(&(*b"????", internal(position))).unwrap();
    assert!(restore(unknown).is_err());

    let tx = transaction();
    let key = super::metadata_key(2, &tx.id).unwrap();
    let valid = |decision, outcome, rows, rows_digest| {
        let entry = Entry {
            transaction: tx.clone(),
            begun: true,
            decision,
            participant: Some(journal::Participant {
                rows,
                outcome,
                receipt: None,
                rows_digest,
            }),
        };
        let mut data = metadata.clone();
        data.push((key.clone(), crate::wire::encode(&entry).unwrap()));
        restore(data).is_ok()
    };
    let write = row(1, b"k", Some(b"value"), tx.commit_time);
    let rows = Some(vec![write.clone()]);
    let repeated = Some(vec![write.clone(), write]);
    let wrong_time = Some(vec![row(1, b"k", None, commit(41))]);
    let committed = Some(Outcome::Commit);
    let digest = Some([1; 32]);
    assert!(valid(committed, None, rows.clone(), None));
    assert!(!valid(committed, None, repeated, None));
    assert!(!valid(committed, None, wrong_time, None));
    assert!(!valid(committed, None, None, None));
    assert!(!valid(committed, None, None, digest));
    assert!(!valid(committed, None, rows.clone(), digest));
    assert!(valid(committed, committed, None, digest));
    assert!(!valid(None, committed, None, digest));
    assert!(!valid(Some(Outcome::Abort), committed, None, digest));
    assert!(!valid(committed, committed, rows.clone(), digest));
    assert!(!valid(committed, committed, rows, None));
    assert!(!valid(committed, committed, None, None));
}

#[test]
fn overwrites_keep_only_fixed_size_evidence_for_completed_intents() {
    use std::collections::BTreeMap;

    let mut index = Index::default();
    let mut metadata = BTreeMap::new();
    let mut latest = BTreeMap::new();
    let mut finished_size = None;
    const COUNT: u64 = 1024;
    for attempt in 1..=COUNT {
        let mut tx = transaction();
        tx.id.attempt = attempt;
        tx.commit_time = commit(attempt);
        let size = if attempt % 2 == 0 { 4096 } else { 1 };
        let value = vec![attempt as u8; size];
        let write = row(1, &[(attempt % 8) as u8], Some(&value), tx.commit_time);
        for record in commit_records(&tx, write) {
            let p = internal(position(index.position.index + 1));
            let bytes = crate::wire::encode(&record).unwrap();
            let fingerprint = index
                .ordered_fingerprint(p, p.into(), raft_host::OrderedEntry::local(Some(&bytes)))
                .unwrap();
            let change = index
                .journal(p, fingerprint, 0, true, &record, Default::default())
                .unwrap();
            metadata.extend(change.metadata().unwrap());
            for row in &change.rows {
                latest.insert(row.key.clone(), row.commit_time);
            }
            index.publish(change);
        }
        let key = super::metadata_key(2, &tx.id).unwrap();
        let size = metadata[&key].len();
        assert_eq!(size, *finished_size.get_or_insert(size));
    }
    assert_eq!(latest.len(), 8);
    for i in COUNT - 7..=COUNT {
        assert_eq!(latest[&vec![(i % 8) as u8]], commit(i));
    }
    // Count retained outcomes and fingerprints separately. Only the original
    // prepared row payload is independent of the number of overwrites.
    let restored = Index::from_metadata(
        metadata.into_iter().collect(),
        index.position.into(),
        0,
        true,
        true,
    )
    .unwrap();
    assert_eq!(restored.transactions, index.transactions);
    assert_eq!(restored.transactions.len(), COUNT as usize);
    assert_eq!(restored.fingerprints.len(), 4 * COUNT as usize);
    for entry in restored.transactions.into_values() {
        let p = entry.participant.unwrap();
        assert_eq!(p.outcome, Some(Outcome::Commit));
        assert!(p.rows.is_none() && p.rows_digest.is_some());
    }
}

fn position(index: u64) -> Position {
    Position { index, term: 1 }
}
fn row(table: u16, key: &[u8], value: Option<&[u8]>, commit_time: CommitTime) -> Row {
    Row {
        table,
        key: key.to_vec(),
        value: value.map(<[u8]>::to_vec),
        commit_time,
    }
}
fn all(db: &Fixture) -> Vec<Row> {
    let mut rows = Vec::new();
    db.visit(|row| {
        rows.push(row);
        Ok(())
    })
    .unwrap();
    rows
}
#[test]
fn committed_rows_reopen_with_tombstones_and_checkpoint_generations() {
    let directory = tempfile::tempdir().unwrap();
    let replica = tempfile::tempdir().unwrap();
    let snapshots = tempfile::tempdir().unwrap();
    let db = Fixture::open(directory.path(), 9, true, b"schema-a").unwrap();
    db.advance(position(1)).unwrap();
    db.advance(position(1)).unwrap();
    let initial = vec![
        row(1, b"a", Some(b"value"), commit(20)),
        row(2, b"b", Some(b"other"), commit(20)),
    ];
    assert_eq!(
        db.apply(position(2), b"transaction one", &initial).unwrap(),
        initial
    );
    db.apply(
        position(3),
        b"transaction two",
        &[row(1, b"a", None, commit(30))],
    )
    .unwrap();
    let err = db
        .apply(
            position(4),
            b"old source",
            &[row(1, b"a", Some(b"stale"), commit(25))],
        )
        .unwrap_err();
    assert_eq!(err.code, crate::wire::ErrorCode::Conflict);
    assert_eq!(err.message, "StaleCommitTime");
    drop(db);
    let db = Fixture::open(directory.path(), 9, true, b"schema-a").unwrap();
    assert_eq!(db.position().unwrap(), position(3));
    db.advance(position(4)).unwrap();
    let expected = vec![row(1, b"a", None, commit(30)), initial[1].clone()];
    assert_eq!(all(&db), expected);
    let checkpoint = snapshots.path().join("snapshot");
    db.create_checkpoint(&checkpoint, position(4)).unwrap();
    let follower = Fixture::open(replica.path(), 9, true, b"schema-a").unwrap();
    follower
        .validate_checkpoint(&checkpoint, position(4))
        .unwrap();
    assert_eq!(follower.position().unwrap(), Position::default());
    follower
        .publish_checkpoint(&checkpoint, position(4))
        .unwrap();
    follower
        .publish_checkpoint(&checkpoint, position(4))
        .unwrap();
    assert_eq!(all(&follower), expected);
    drop(db);
    assert!(Fixture::open(directory.path(), 9, true, b"different schema").is_err());
    let recovered = Fixture::open(directory.path(), 9, true, b"schema-a").unwrap();
    assert_eq!(recovered.position().unwrap(), position(4));
    assert_eq!(all(&recovered), expected);
    recovered
        .apply(
            position(3),
            b"transaction two",
            &[row(1, b"a", None, commit(30))],
        )
        .unwrap();
    assert!(recovered
        .apply(
            position(3),
            b"changed identity",
            &[row(1, b"a", None, commit(30))]
        )
        .is_err());
    assert!(recovered
        .apply(
            position(3),
            b"transaction two",
            &[row(1, b"a", Some(b"changed effect"), commit(30))]
        )
        .is_err());
}

fn commit(p: u64) -> CommitTime {
    CommitTime::new(
        MakoTimestamp::new(p, 0, 1).unwrap(),
        DistributedTerm::new(0).unwrap(),
    )
}

#[test]
fn streamed_receipts_validate_the_whole_span_and_fetch_evicted_predecessors() {
    let root = tempfile::tempdir().unwrap();
    let db = Fixture::open(root.path(), 1, true, b"receipt-stream").unwrap();
    let restore = || Index::from_live(
        &db.application, db.application.position().unwrap(), 0, true, true, Some(1),
    ).unwrap();
    let mut index = restore();
    for i in 1..=32 {
        let at = internal(position(i));
        let fingerprint = index.ordered_fingerprint(at, at.into(), raft_host::OrderedEntry::local(None)).unwrap();
        db.save(index.no_op(at, fingerprint).unwrap()).unwrap();
        index.publish(index.no_op(at, fingerprint).unwrap());
        assert_eq!(index.fingerprints.len(), 1);
    }
    let dense = db.index().unwrap();
    for index in [index, restore()] {
        assert_eq!(index.fingerprints.len(), 1);
        assert_eq!(index.fingerprints.last_key_value().unwrap().0, &32);
        assert!(dense.matches_range(&index, 1, 32).unwrap());
        for i in 2..32 {
            let at = internal(position(i));
            let digest = index.ordered_fingerprint(at, at.into(), raft_host::OrderedEntry::local(None)).unwrap();
            assert_eq!(digest, dense.fingerprints[&i].1);
            assert!(index.no_op(at, digest).unwrap().duplicate);
            assert!(index.no_op(at, [0; 32]).is_err());
        }
    }

    let metadata = db.application.metadata().unwrap();
    let read = |rows: &mako_storage_api::Metadata| {
        let mut stream = super::MetadataReader::default();
        for (key, value) in rows {
            if !stream.visit(key, value) { break; }
        }
        stream.finish(external(position(32)), 0, true, true)
    };
    assert_eq!(read(&metadata).unwrap().fingerprints.len(), 1);
    let at = metadata.iter().position(|(key, _)| *key == super::receipt_key(9)).unwrap();
    let mut gap = metadata.clone();
    gap.remove(at);
    assert!(read(&gap).is_err());
    for term in [0u64, 2] {
        let mut changed = metadata.clone();
        changed[at].1 = crate::wire::encode(&(term, [0u8; 32])).unwrap();
        assert!(read(&changed).is_err());
    }
    let mut repeated = metadata.clone();
    repeated.insert(at, metadata[at].clone());
    assert!(read(&repeated).is_err());
    let mut malformed = metadata;
    malformed[at].0.push(0);
    assert!(read(&malformed).is_err());
}
