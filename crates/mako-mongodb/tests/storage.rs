use bson::{doc, Bson};
use mako_mongodb::{error::Error, storage::Store};

#[test]
fn documents_catalog_and_numeric_id_uniqueness_are_durable() {
    let directory = tempfile::tempdir().unwrap();
    {
        let store = Store::open(directory.path()).unwrap();
        let mut worker = store.attach_worker().unwrap();
        store.transaction(&mut worker, |tx| {
            tx.insert("test", "items", &doc! { "_id": 7i32, "value": "persisted", "nested": { "array": [1, true, null] } })?;
            Ok(())
        }).unwrap();
        let duplicate = store
            .transaction(&mut worker, |tx| {
                tx.insert("test", "items", &doc! { "_id": 7i64 })
            })
            .unwrap_err();
        assert_eq!(duplicate.code, 11000);
    }
    let store = Store::open(directory.path()).unwrap();
    let mut worker = store.attach_worker().unwrap();
    let document = store
        .transaction(&mut worker, |tx| tx.get("test", "items", &Bson::Int64(7)))
        .unwrap()
        .unwrap();
    assert_eq!(document.get_str("value").unwrap(), "persisted");
    assert!(matches!(document.get("_id"), Some(Bson::Int32(7))));
}

#[test]
fn failed_transaction_leaves_no_catalog_or_partial_documents() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(directory.path()).unwrap();
    let mut worker = store.attach_worker().unwrap();
    let result: Result<(), Error> = store.transaction(&mut worker, |tx| {
        tx.insert("test", "rolled_back", &doc! { "_id": 1 })?;
        Err(Error::bad_value("deliberate abort"))
    });
    assert!(result.is_err());
    store
        .transaction(&mut worker, |tx| {
            assert!(tx.get("test", "rolled_back", &Bson::Int32(1))?.is_none());
            tx.create_collection("test", "rolled_back")?;
            Ok(())
        })
        .unwrap();
}

#[test]
fn paginated_scans_do_not_cross_collections_and_delete_is_atomic() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(directory.path()).unwrap();
    let mut worker = store.attach_worker().unwrap();
    store
        .transaction(&mut worker, |tx| {
            for id in ["a", "b", "c"] {
                tx.insert("test", "items", &doc! { "_id": id })?;
            }
            tx.insert("test", "other", &doc! { "_id": "x" })?;
            Ok(())
        })
        .unwrap();
    let first = store
        .transaction(&mut worker, |tx| tx.scan("test", "items", None, 2))
        .unwrap();
    let second = store
        .transaction(&mut worker, |tx| {
            tx.scan("test", "items", Some(&first[1].0), 2)
        })
        .unwrap();
    assert_eq!(first.len(), 2);
    assert_eq!(second.len(), 1);
    assert_eq!(second[0].1.get_str("_id").unwrap(), "c");
    store
        .transaction(&mut worker, |tx| {
            assert!(tx.delete("test", "items", &Bson::String("b".into()))?);
            assert!(!tx.delete("test", "items", &Bson::String("b".into()))?);
            assert!(tx
                .get("test", "other", &Bson::String("x".into()))?
                .is_some());
            Ok(())
        })
        .unwrap();
}

#[test]
fn concurrent_inserts_enforce_one_unique_identifier() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(directory.path()).unwrap();
    let successes = std::thread::scope(|scope| {
        let mut workers = Vec::new();
        for value in 0..16 {
            let store = store.clone();
            workers.push(scope.spawn(move || {
                let mut worker = store.attach_worker().unwrap();
                match store.transaction(&mut worker, |tx| {
                    tx.insert("test", "unique", &doc! { "_id": "one", "value": value })
                }) {
                    Ok(_) => 1,
                    Err(error) => {
                        assert_eq!(error.code, 11000);
                        0
                    }
                }
            }));
        }
        workers
            .into_iter()
            .map(|worker| worker.join().unwrap())
            .sum::<usize>()
    });
    assert_eq!(successes, 1);
}
