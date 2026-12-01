use super::*;
use std::ops::Bound::{Excluded, Included};

pub fn bounded_catalog_views(db: &Database) {
    let t = table(db);
    let second = table(db);
    let mut writer = Session::new(db);
    let mut seed = writer.begin_participant(0).unwrap();
    for key in [b"a/".as_slice(), b"a/\0", b"a/z", b"a0", b"\xff"] {
        seed.mutate(&t, 1, Mutation::Put, key, key, false).unwrap();
    }
    commit(seed);
    let old = db.capture_catalog_read_view(&t, b"a/").unwrap();
    let other = db.capture_catalog_read_view(&t, b"b/").unwrap();
    let table2 = db.capture_catalog_read_view(&second, b"a/").unwrap();
    assert!(old.catalog_facts().unwrap().is_current());
    for reverse in [false, true] {
        let rows = old
            .scan(Included(b"a/"), Excluded(b"a0"), reverse, 8)
            .unwrap();
        let mut expected = vec![b"a/".to_vec(), b"a/\0".to_vec(), b"a/z".to_vec()];
        if reverse {
            expected.reverse();
        }
        assert_eq!(
            rows.into_iter().map(|r| r.key).collect::<Vec<_>>(),
            expected
        );
        assert_eq!(
            old.scan(Unbounded, Unbounded, reverse, 0).unwrap_err().kind,
            ErrorKind::InvalidUse
        );
        assert_eq!(
            old.scan(Included(b"a/"), Included(b"a0"), reverse, 8)
                .unwrap_err()
                .kind,
            ErrorKind::InvalidUse
        );
    }
    assert_eq!(old.get(b"a0").unwrap_err().kind, ErrorKind::InvalidUse);
    let mut owner = Session::new(db);
    let mut reader = owner.begin_participant(0).unwrap();
    reader.capture_read_view().unwrap();
    let mut update = writer.begin_participant(0).unwrap();
    update
        .mutate(&t, 1, Mutation::Put, b"a/z", b"later", false)
        .unwrap();
    commit(update);
    let fresh = db.capture_catalog_read_view(&t, b"a/").unwrap();
    assert!(!old.catalog_facts().unwrap().is_current());
    assert!(fresh.catalog_facts().unwrap().is_current());
    assert!(other.catalog_facts().unwrap().is_current());
    assert!(table2.catalog_facts().unwrap().is_current());
    assert!(!other.read_view_facts().unwrap().is_current());
    assert_eq!(old.get(b"a/z").unwrap().value, Some(b"a/z".to_vec()));
    assert_eq!(fresh.get(b"a/z").unwrap().value, Some(b"later".to_vec()));
    assert_eq!(reader.get(&t, b"a/z").unwrap().value, Some(b"a/z".to_vec()));
    reader
        .mutate(&t, 1, Mutation::Put, b"a/private", b"hidden", false)
        .unwrap();
    assert_eq!(
        db.capture_catalog_read_view(&t, b"a/")
            .unwrap()
            .get(b"a/private")
            .unwrap()
            .value,
        None
    );
    assert_eq!(
        reader.get(&t, b"a/private").unwrap().value,
        Some(b"hidden".to_vec())
    );
    reader.finish(false).unwrap();
    drop(owner);
    drop(writer);
    old.check_lifetime().unwrap();
    assert_eq!(old.get(b"a/z").unwrap().value, Some(b"a/z".to_vec()));
    let foreign = crate::model::database();
    assert_eq!(
        foreign
            .capture_catalog_read_view(&t, b"a/")
            .err()
            .unwrap()
            .kind,
        ErrorKind::InvalidUse
    );
}

pub fn catalog_view_capacity(db: &Database) {
    let t = table(db);
    let mut views: Vec<_> = (0..128).map(|_| db.capture_read_view().unwrap()).collect();
    for _ in 0..256 {
        assert_eq!(
            db.capture_catalog_read_view(&t, b"a/").err().unwrap().kind,
            ErrorKind::Capacity
        );
    }
    views.pop();
    let view = db.capture_catalog_read_view(&t, b"a/").unwrap();
    let copy = view.clone();
    drop(view);
    assert_eq!(
        db.capture_read_view().err().unwrap().kind,
        ErrorKind::Capacity
    );
    assert_eq!(copy.get(b"a/missing").unwrap().value, None);
    drop(copy);
    drop(views);
    let views: Vec<_> = (0..128)
        .map(|_| db.capture_catalog_read_view(&t, b"a/").unwrap())
        .collect();
    assert!(views
        .iter()
        .all(|v| v.catalog_facts().unwrap().is_current()));
    assert_eq!(
        db.capture_catalog_read_view(&t, b"a/").err().unwrap().kind,
        ErrorKind::Capacity
    );
}
