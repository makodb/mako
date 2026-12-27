//! Identical histories for both native adapters, including owner-lane dispatch.
use super::*;
use std::ops::Bound::{Excluded, Included};
use CatalogWriterAdmission::*;

impl SessionParticipant<'_> {
    fn bind(&mut self, view: Arc<dyn CatalogReadViewBackend>) -> Result<CatalogAlias> {
        self.step(move |p| p.bind_catalog_view(view))
    }
    fn stage_alias(
        &mut self,
        alias: &CatalogAlias,
        attempt: u64,
    ) -> Result<CatalogWriterAdmission> {
        let alias = alias.clone();
        self.step(move |p| p.stage_catalog_writer(&alias, attempt))
    }
    fn confirm_alias(&mut self, alias: &CatalogAlias, attempt: u64) -> Result<()> {
        let alias = alias.clone();
        self.step(move |p| p.confirm_catalog_writer(&alias, attempt))
    }
    fn cancel_alias(&mut self, alias: &CatalogAlias, attempt: u64) -> Result<()> {
        let alias = alias.clone();
        self.step(move |p| p.cancel_catalog_writer(&alias, attempt))
    }
    fn alias_get(&mut self, alias: &CatalogAlias, key: &[u8]) -> Result<VersionedValue> {
        let (alias, key) = (alias.clone(), key.to_vec());
        self.step(move |p| p.catalog_get(&alias, &key))
    }
    fn alias_mutate(
        &mut self,
        alias: &CatalogAlias,
        id: u16,
        m: Mutation,
        key: &[u8],
        value: &[u8],
    ) -> Result<bool> {
        let (alias, key, value) = (alias.clone(), key.to_vec(), value.to_vec());
        self.step(move |p| p.catalog_mutate(&alias, id, m, &key, &value, false))
    }
    fn alias_scan(
        &mut self,
        alias: &CatalogAlias,
        lo: Bound<&[u8]>,
        hi: Bound<&[u8]>,
        reverse: bool,
        limit: usize,
    ) -> Result<VersionedScan> {
        let (alias, lo, hi) = (alias.clone(), lo.map(Vec::from), hi.map(Vec::from));
        self.step(move |p| {
            p.catalog_scan(
                &alias,
                lo.as_ref().map(Vec::as_slice),
                hi.as_ref().map(Vec::as_slice),
                reverse,
                limit,
            )
        })
    }
}
fn bind(
    db: &Database,
    table: &Table,
    p: &mut SessionParticipant<'_>,
    prefix: &[u8],
) -> CatalogAlias {
    p.bind(db.capture_catalog_read_view(table, prefix).unwrap())
        .unwrap()
}
fn admit(p: &mut SessionParticipant<'_>, alias: &CatalogAlias, attempt: u64) {
    assert_eq!(p.stage_alias(alias, attempt).unwrap(), Pending);
    assert!(alias.is_writer_pending() && !alias.is_writable());
    p.confirm_alias(alias, attempt).unwrap();
    assert!(alias.is_writable() && !alias.is_writer_pending());
}
fn scan(
    p: &mut SessionParticipant<'_>,
    alias: &CatalogAlias,
    reverse: bool,
    limit: usize,
) -> VersionedScan {
    let mut end = alias.prefix().to_vec();
    *end.last_mut().unwrap() += 1;
    p.alias_scan(
        alias,
        Included(alias.prefix()),
        Excluded(&end),
        reverse,
        limit,
    )
    .unwrap()
}
fn complete(mut p: SessionParticipant<'_>) -> Vec<RedoRow> {
    p.lock().unwrap();
    let timestamp = p.timestamp().unwrap();
    p.validate().unwrap();
    let time = CommitTime::new(
        timestamp,
        sto_core::clock::distributed::DistributedTerm::new(0).unwrap(),
    );
    let redo = p.prepared_rows(time).unwrap();
    p.install(timestamp).unwrap();
    assert_eq!(p.finish(true).unwrap().commit_time, time);
    redo
}

pub fn stale_alias_and_fresh_writer(db: &Database) {
    let t = table(db);
    let mut writer = Session::new(db);
    writer.replay(&t, b"a/key", Some(b"old"), time(10)).unwrap();
    let mut owner = Session::new(db);
    let mut p = owner.begin_participant(0).unwrap();
    p.capture_read_view().unwrap();
    let old = bind(db, &t, &mut p, b"a/");
    assert_eq!(p.alias_get(&old, b"a/key").unwrap().commit_time, time(10));
    scan(&mut p, &old, false, 8);
    writer.replay(&t, b"a/key", Some(b"new"), time(20)).unwrap();
    let fresh = bind(db, &t, &mut p, b"a/");
    assert_eq!(p.stage_alias(&old, 1).unwrap(), SnapshotChanged);
    admit(&mut p, &fresh, 1);
    assert!(p
        .alias_mutate(&fresh, 7, Mutation::Put, b"a/key", b"private")
        .unwrap());
    assert_eq!(
        p.alias_get(&fresh, b"a/key").unwrap(),
        VersionedValue {
            value: Some(b"private".to_vec()),
            commit_time: time(20)
        }
    );
    assert_eq!(
        p.alias_get(&old, b"a/key").unwrap().value,
        Some(b"old".to_vec())
    );
    assert_eq!(scan(&mut p, &old, false, 8).rows[0].value, b"old");
    assert_eq!(scan(&mut p, &fresh, false, 8).rows[0].value, b"private");
    let redo = complete(p);
    assert_eq!(redo.len(), 1);
    assert_eq!(redo[0].table, 7);
    assert_eq!(redo[0].value, Some(b"private".to_vec()));
    assert_eq!(read(db, &t, b"a/key").value, Some(b"private".to_vec()));
}

pub fn tentative_cancellation_and_retain(db: &Database) {
    let t = table(db);
    let mut owner = Session::new(db);
    let mut p = owner.begin_participant(0).unwrap();
    p.capture_read_view().unwrap();
    let view = db.capture_catalog_read_view(&t, b"a/").unwrap();
    let a = p.bind(view.clone()).unwrap();
    let copy = p.bind(view).unwrap();
    let other = bind(db, &t, &mut p, b"a/");
    assert_eq!(p.stage_alias(&a, 1).unwrap(), Pending);
    assert!(copy.is_writer_pending());
    assert_eq!(p.stage_alias(&other, 1).unwrap(), WriterBusy);
    assert_eq!(p.seal_read_view().unwrap_err().kind, ErrorKind::InvalidUse);
    assert_eq!(
        p.alias_mutate(&a, 1, Mutation::Put, b"a/key", b"bad")
            .unwrap_err()
            .kind,
        ErrorKind::InvalidUse
    );
    p.retain();
    let mut p = owner.resume_participant().unwrap();
    p.cancel_alias(&copy, 1).unwrap();
    p.cancel_alias(&a, 1).unwrap();
    assert!(!a.is_writer_pending());
    assert_eq!(
        p.confirm_alias(&a, 1).unwrap_err().kind,
        ErrorKind::InvalidUse
    );
    admit(&mut p, &other, 2);
    assert_eq!(p.stage_alias(&other, 3).unwrap(), AlreadyWritable);
    assert_eq!(
        p.cancel_alias(&other, 2).unwrap_err().kind,
        ErrorKind::InvalidUse
    );
    p.alias_mutate(&other, 1, Mutation::Put, b"a/key", b"kept")
        .unwrap();
    assert!(p.alias_get(&a, b"a/key").unwrap().value.is_none());
    assert_eq!(complete(p)[0].value, Some(b"kept".to_vec()));
}

pub fn private_scans_and_original_dependencies(db: &Database) {
    let t = table(db);
    let mut writer = Session::new(db);
    for (key, value, n) in [
        (b"a/a", Some(b"old".as_slice()), 10),
        (b"a/c", Some(b"remove".as_slice()), 20),
        (b"a/z", None, 90),
    ] {
        writer.replay(&t, key, value, time(n)).unwrap();
    }
    let mut owner = Session::new(db);
    let mut p = owner.begin_participant(0).unwrap();
    let a = bind(db, &t, &mut p, b"a/");
    let b = bind(db, &t, &mut p, b"b/");
    scan(&mut p, &a, false, 8);
    writer
        .replay(&t, b"b/foreign", Some(b"foreign"), time(100))
        .unwrap();
    admit(&mut p, &a, 1);
    assert_eq!(p.stage_alias(&b, 1).unwrap(), SnapshotChanged);
    p.alias_mutate(&a, 1, Mutation::Put, b"a/a", b"updated")
        .unwrap();
    p.alias_mutate(&a, 1, Mutation::Insert, b"a/b", b"inserted")
        .unwrap();
    p.alias_mutate(&a, 1, Mutation::Remove, b"a/c", b"")
        .unwrap();
    assert!(!p
        .alias_mutate(&a, 1, Mutation::Insert, b"a/a", b"bad")
        .unwrap());
    assert!(!p
        .alias_mutate(&a, 1, Mutation::Remove, b"a/missing", b"")
        .unwrap());
    for reverse in [false, true] {
        let page = scan(&mut p, &a, reverse, 1);
        assert_eq!(page.read_dependency, time(90).timestamp());
        assert_eq!(
            page.rows[0].value,
            if reverse {
                b"inserted".as_slice()
            } else {
                b"updated".as_slice()
            }
        );
        assert_eq!(scan(&mut p, &a, reverse, 8).rows.len(), 2);
    }
    let redo = complete(p);
    assert_eq!(redo.len(), 3);
    assert!(redo.iter().any(|r| r.key == b"a/c" && r.value.is_none()));
}

pub fn foreign_frames_and_scoped_argument_refusals(db: &Database) {
    let t = table(db);
    let mut first = Session::new(db);
    let mut second = Session::new(db);
    let mut p = first.begin_participant(0).unwrap();
    let old = bind(db, &t, &mut p, b"a/");
    let mut q = second.begin_participant(0).unwrap();
    let own = bind(db, &t, &mut q, b"a/");
    assert_eq!(
        q.stage_alias(&old, 1).unwrap_err().kind,
        ErrorKind::InvalidUse
    );
    assert_eq!(
        q.alias_get(&old, b"a/key").unwrap_err().kind,
        ErrorKind::InvalidUse
    );
    assert_eq!(
        q.alias_get(&own, b"b/key").unwrap_err().kind,
        ErrorKind::InvalidUse
    );
    assert_eq!(
        q.alias_scan(&own, Unbounded, Unbounded, false, 0)
            .unwrap_err()
            .kind,
        ErrorKind::InvalidUse
    );
    assert_eq!(
        q.alias_scan(&own, Included(b"a/"), Excluded(b"a0"), false, 4097)
            .unwrap_err()
            .kind,
        ErrorKind::Capacity
    );
    let mut long = b"a/".to_vec();
    long.resize(sto_core::limits::MAX_KEY + 1, 0);
    assert_eq!(
        q.alias_get(&own, &long).unwrap_err().kind,
        ErrorKind::Capacity
    );
    admit(&mut q, &own, 1);
    assert_eq!(
        q.alias_mutate(
            &own,
            1,
            Mutation::Put,
            b"a/large",
            &vec![0; sto_core::limits::MAX_VALUE + 1]
        )
        .unwrap_err()
        .kind,
        ErrorKind::Capacity
    );
    q.alias_mutate(&own, 1, Mutation::Put, b"a/key", b"own")
        .unwrap();
    complete(q);
    p.finish(false).unwrap();
    let mut p = first.begin_participant(0).unwrap();
    assert_eq!(
        p.alias_get(&old, b"a/key").unwrap_err().kind,
        ErrorKind::InvalidUse
    );
    assert_eq!(p.get(&t, b"a/key").unwrap().value, Some(b"own".to_vec()));
    complete(p);
}

pub fn pending_completion_and_rollback(db: &Database) {
    let t = table(db);
    let mut owner = Session::new(db);
    let mut p = owner.begin_participant(0).unwrap();
    let a = bind(db, &t, &mut p, b"a/");
    p.stage_alias(&a, 1).unwrap();
    assert_eq!(p.validate().unwrap_err().kind, ErrorKind::Conflict);
    p.finish(false).unwrap();
    let mut p = owner.begin_participant(0).unwrap();
    let a = bind(db, &t, &mut p, b"a/");
    admit(&mut p, &a, 1);
    p.alias_mutate(&a, 1, Mutation::Put, b"a/private", b"discard")
        .unwrap();
    p.lock().unwrap();
    p.finish(false).unwrap();
    assert_eq!(read(db, &t, b"a/private").value, None);
    let view = db.capture_catalog_read_view(&t, b"a/").unwrap();
    assert!(view.catalog_facts().unwrap().is_current());
}

pub fn legacy_and_alias_conflict_domains(db: &Database) {
    let t = table(db);
    let mut writer = Session::new(db);
    writer.replay(&t, b"a/key", Some(b"old"), time(10)).unwrap();
    let mut owner = Session::new(db);
    let mut p = owner.begin_participant(0).unwrap();
    let a = bind(db, &t, &mut p, b"a/");
    p.stage_alias(&a, 1).unwrap();
    for m in [Mutation::Put, Mutation::Insert, Mutation::Remove] {
        assert_eq!(
            p.mutate(&t, 1, m, b"a/key", b"bad", false)
                .unwrap_err()
                .kind,
            ErrorKind::InvalidUse
        );
    }
    p.confirm_alias(&a, 1).unwrap();
    scan(&mut p, &a, false, 8);
    p.alias_mutate(&a, 1, Mutation::Put, b"a/own", b"own")
        .unwrap();
    writer
        .replay(&t, b"a/phantom", Some(b"new"), time(20))
        .unwrap();
    assert_eq!(p.validate().unwrap_err().kind, ErrorKind::Conflict);
    p.finish(false).unwrap();
    let mut p = owner.begin_participant(0).unwrap();
    p.get(&t, b"b/missing").unwrap();
    let a = bind(db, &t, &mut p, b"a/");
    p.stage_alias(&a, 1).unwrap();
    p.cancel_alias(&a, 1).unwrap();
    writer
        .replay(&t, b"b/missing", Some(b"new"), time(30))
        .unwrap();
    assert_eq!(p.validate().unwrap_err().kind, ErrorKind::Conflict);
    p.finish(false).unwrap();
}

pub fn journal_ids_and_independent_tables(db: &Database) {
    let one = table(db);
    let two = table(db);
    let mut owner = Session::new(db);
    let mut p = owner.begin_participant(0).unwrap();
    let a = bind(db, &one, &mut p, b"a/");
    let b = bind(db, &two, &mut p, b"a/");
    admit(&mut p, &a, 1);
    admit(&mut p, &b, 1);
    p.alias_mutate(&a, 17, Mutation::Put, b"a/key", b"one")
        .unwrap();
    for id in [0, 0x8000, 18] {
        assert_eq!(
            p.alias_mutate(&a, id, Mutation::Put, b"a/no", b"bad")
                .unwrap_err()
                .kind,
            ErrorKind::InvalidUse
        );
    }
    assert_eq!(
        p.alias_mutate(&b, 17, Mutation::Put, b"a/no", b"bad")
            .unwrap_err()
            .kind,
        ErrorKind::InvalidUse
    );
    p.alias_mutate(&b, 18, Mutation::Put, b"a/key", b"two")
        .unwrap();
    let redo = complete(p);
    assert_eq!(redo.len(), 2);
    assert!(redo
        .iter()
        .any(|r| r.table == 17 && r.value.as_deref() == Some(b"one")));
    assert!(redo
        .iter()
        .any(|r| r.table == 18 && r.value.as_deref() == Some(b"two")));
    assert_eq!(read(db, &one, b"a/key").value, Some(b"one".to_vec()));
    assert_eq!(read(db, &two, b"a/key").value, Some(b"two".to_vec()));
}

pub fn aliases_release_pin_capacity(db: &Database) {
    let t = table(db);
    let views: Vec<_> = (0..128)
        .map(|_| db.capture_catalog_read_view(&t, b"a/").unwrap())
        .collect();
    let mut owner = Session::new(db);
    let mut p = owner.begin_participant(0).unwrap();
    let aliases: Vec<_> = views.iter().map(|v| p.bind(v.clone()).unwrap()).collect();
    for view in &views {
        p.bind(view.clone()).unwrap();
    }
    admit(&mut p, &aliases[0], 1);
    p.alias_mutate(&aliases[0], 1, Mutation::Put, b"a/own", b"own")
        .unwrap();
    assert_eq!(complete(p).len(), 1);
    drop(aliases);
    drop(views);
    let views: Vec<_> = (0..128)
        .map(|_| db.capture_catalog_read_view(&t, b"a/").unwrap())
        .collect();
    assert!(views
        .iter()
        .all(|v| v.catalog_facts().unwrap().is_current()));
}

pub fn foreign_databases(db: &Database, foreign: &Database) {
    let own_table = table(db);
    let foreign_table = table(foreign);
    let foreign_view = foreign
        .capture_catalog_read_view(&foreign_table, b"a/")
        .unwrap();
    let mut owner = Session::new(db);
    let mut p = owner.begin_participant(0).unwrap();
    let a = bind(db, &own_table, &mut p, b"a/");
    assert_eq!(
        p.bind(foreign_view).err().unwrap().kind,
        ErrorKind::InvalidUse
    );
    admit(&mut p, &a, 1);
    p.alias_mutate(&a, 1, Mutation::Put, b"a/own", b"good")
        .unwrap();
    assert_eq!(complete(p).len(), 1);
}
