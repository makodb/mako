use bson::{doc, Bson, Decimal128};
use mako_mongodb::{error::Error, storage::Store, MAX_BSON_BYTES};
use std::str::FromStr;

fn sized_document(id: i32, bytes: usize) -> bson::Document {
    let mut document = doc! { "_id": id, "payload": "" };
    let overhead = bson::to_vec(&document).unwrap().len();
    document.insert("payload", "x".repeat(bytes - overhead));
    assert_eq!(bson::to_vec(&document).unwrap().len(), bytes);
    document
}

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

#[test]
fn full_size_document_survives_reopen_and_oversize_insert_leaves_no_collection() {
    let directory = tempfile::tempdir().unwrap();
    let document = sized_document(1, MAX_BSON_BYTES);
    {
        let store = Store::open(directory.path()).unwrap();
        let mut worker = store.attach_worker().unwrap();
        store
            .transaction(&mut worker, |tx| tx.insert("test", "full", &document))
            .unwrap();
        let oversized = sized_document(2, MAX_BSON_BYTES + 1);
        let error = store
            .transaction(&mut worker, |tx| tx.insert("test", "oversized", &oversized))
            .unwrap_err();
        assert_eq!(error.code, 10334);
        store
            .transaction(&mut worker, |tx| tx.create_collection("test", "oversized"))
            .unwrap();
    }
    let store = Store::open(directory.path()).unwrap();
    let mut worker = store.attach_worker().unwrap();
    let actual = store
        .transaction(&mut worker, |tx| tx.get("test", "full", &Bson::Int32(1)))
        .unwrap();
    assert_eq!(actual.as_ref(), Some(&document));
    let scanned = store
        .transaction(&mut worker, |tx| tx.scan_batch("test", "full", None, 100))
        .unwrap();
    assert_eq!(scanned.rows.len(), 1);
    assert_eq!(scanned.rows[0].1, document);
    assert!(!scanned.has_more);
}

#[test]
fn cursor_byte_limit_is_inclusive_and_continuation_does_not_skip_a_document() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(directory.path()).unwrap();
    let mut worker = store.attach_worker().unwrap();
    for id in 0..3 {
        let document = sized_document(id, MAX_BSON_BYTES / 2);
        store
            .transaction(&mut worker, |tx| tx.insert("test", "items", &document))
            .unwrap();
    }
    let first = store
        .transaction(&mut worker, |tx| tx.scan_batch("test", "items", None, 100))
        .unwrap();
    assert_eq!(first.rows.len(), 2);
    assert!(first.has_more);
    let second = store
        .transaction(&mut worker, |tx| {
            tx.scan_batch("test", "items", Some(&first.rows[1].0), 100)
        })
        .unwrap();
    assert_eq!(second.rows.len(), 1);
    assert_eq!(second.rows[0].1.get_i32("_id").unwrap(), 2);
    assert!(!second.has_more);
    let limited = store
        .transaction(&mut worker, |tx| tx.scan_batch("test", "items", None, 1))
        .unwrap();
    assert_eq!(limited.rows.len(), 1);
    assert!(limited.has_more);
}

#[test]
fn numeric_identifier_equality_and_precision_survive_reopen() {
    let directory = tempfile::tempdir().unwrap();
    let fraction = Decimal128::from_str("1.2500").unwrap();
    let exact = (1i64 << 53) + 1;
    {
        let store = Store::open(directory.path()).unwrap();
        let mut worker = store.attach_worker().unwrap();
        for document in [
            doc! { "_id": fraction, "marker": "fraction" },
            doc! { "_id": Decimal128::from_str(&exact.to_string()).unwrap(), "marker": "exact" },
            doc! { "_id": exact as f64, "marker": "rounded" },
        ] {
            store
                .transaction(&mut worker, |tx| tx.insert("test", "numbers", &document))
                .unwrap();
        }
    }
    let store = Store::open(directory.path()).unwrap();
    let mut worker = store.attach_worker().unwrap();
    for (identifier, marker) in [
        (Bson::Double(1.25), "fraction"),
        (Bson::Int64(exact), "exact"),
        (Bson::Int64(exact - 1), "rounded"),
    ] {
        let document = store
            .transaction(&mut worker, |tx| tx.get("test", "numbers", &identifier))
            .unwrap()
            .unwrap();
        assert_eq!(document.get_str("marker").unwrap(), marker);
        if marker == "fraction" {
            assert_eq!(document.get("_id"), Some(&Bson::Decimal128(fraction)));
        }
        let error = store
            .transaction(&mut worker, |tx| {
                tx.insert("test", "numbers", &doc! { "_id": identifier })
            })
            .unwrap_err();
        assert_eq!(error.code, 11000);
    }
}
