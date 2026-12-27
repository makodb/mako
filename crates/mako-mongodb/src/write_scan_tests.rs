use super::*;
use crate::storage::Worker;
use crate::{find_modify::Write, storage::Store, update::Update};
use bson::{doc, Bson};
use std::sync::Arc;

struct Fixture {
    store: Arc<Store>,
    worker: Worker,
    _directory: tempfile::TempDir,
}

impl Fixture {
    fn new() -> Self {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(directory.path()).unwrap();
        let mut worker = store.attach_worker().unwrap();
        store
            .transaction(&mut worker, |tx| {
                for id in 0..8 {
                    tx.insert(
                        "writes",
                        "rows",
                        &doc! {"_id": id, "n": id, "m": id, "hits": 0},
                    )?;
                }
                Ok(())
            })
            .unwrap();
        let indexes = ["n", "m"].map(|name| {
            crate::index_spec::normalize(&doc! {"key": {name: 1}, "name": name}).unwrap()
        });
        store
            .create_indexes(&mut worker, "writes", "rows", &indexes)
            .unwrap();
        Self {
            store,
            worker,
            _directory: directory,
        }
    }

    fn cursor(&mut self, hint: Hint) -> Cursor {
        self.store
            .transaction(&mut self.worker, |tx| {
                Cursor::new(
                    tx,
                    "writes",
                    "rows",
                    Query::parse(&doc! {"n": {"$gte": 0}, "m": {"$gte": 0}})?,
                    &hint,
                    false,
                    None,
                )
            })
            .unwrap()
    }

    fn set(&mut self, id: i32, fields: Document) {
        self.store
            .transaction(&mut self.worker, |tx| {
                tx.update_next(
                    "writes",
                    "rows",
                    None,
                    &Query::parse(&doc! {"_id": id})?,
                    &Update::parse(&Bson::Document(doc! {"$set": fields}), false, &[])?,
                    false,
                )?;
                Ok(())
            })
            .unwrap();
    }
}

#[test]
fn write_plan_optimization_preserves_query_expression_error_order() {
    let mut fixture = Fixture::new();
    for (expression, code) in [
        (doc! {"$setIsSubset":["$missing",[1]]}, 17046),
        (doc! {"$setIsSubset":["$n",[1]]}, 17046),
        (doc! {"$setEquals":[["$n"],{"$divide":["$n",0]},[9]]}, 2),
    ] {
        let query = Query::parse(&doc! {"$expr":expression}).unwrap();
        for hint in [
            None,
            Some(Bson::String("_id_".into())),
            Some(Bson::String("n".into())),
            Some(Bson::Document(doc! {"$natural":1})),
        ] {
            let hint = Hint::parse(hint.as_ref()).unwrap();
            let mut cursor = fixture
                .store
                .read_transaction(&mut fixture.worker, |tx| {
                    Cursor::new(tx, "writes", "rows", query.clone(), &hint, false, None)
                })
                .unwrap();
            let error = loop {
                match fixture
                    .store
                    .read_transaction(&mut fixture.worker, |tx| cursor.work(tx, "writes", "rows"))
                {
                    Err(error) => break error,
                    Ok(Step::NeedTime) => (),
                    Ok(_) => panic!("write predicate skipped an expression error"),
                }
            };
            assert_eq!(error.code, code);
        }
    }
}

#[test]
fn buffered_write_trials_refetch_changed_rows_and_skip_recreated_incarnations() {
    let mut fixture = Fixture::new();
    let mut cursor = fixture.cursor(Hint::None);
    fixture.set(1, doc! {"n": -1});
    fixture.set(3, doc! {"n": 100, "m": 100});
    fixture
        .store
        .transaction(&mut fixture.worker, |tx| {
            tx.delete("writes", "rows", &Bson::Int32(2))?;
            tx.insert(
                "writes",
                "rows",
                &doc! {"_id": 2, "n": 2, "m": 2, "recreated": true},
            )?;
            Ok(())
        })
        .unwrap();
    let mut rows = Vec::new();
    loop {
        match fixture
            .store
            .transaction(&mut fixture.worker, |tx| {
                cursor.validate(tx, "writes", "rows")?;
                cursor.work(tx, "writes", "rows")
            })
            .unwrap()
        {
            Step::Advanced((_, row)) => rows.push(row),
            Step::NeedTime => (),
            Step::Eof => break,
        }
    }
    assert_eq!(
        rows.iter()
            .map(|row| row.get_i32("_id").unwrap())
            .collect::<Vec<_>>(),
        vec![0, 3, 4, 5, 6, 7]
    );
    assert_eq!(rows[1].get_i32("n"), Ok(100));
    assert_eq!(rows[1].get_i32("m"), Ok(100));
}

#[test]
fn indexed_multi_updates_remember_moved_records_across_external_changes() {
    let mut fixture = Fixture::new();
    let query = doc! {"n": {"$gte": 0}};
    let update = Bson::Document(doc! {"$inc": {"n": 1, "hits": 1}});
    let hint = Bson::String("n".into());
    let mut prepared = Write {
        database: "writes",
        collection: "rows",
        query: &query,
        update: Some(&update),
        array_filters: None,
        sort: None,
        hint: Some(&hint),
        variables: None,
        constants: None,
        collation: None,
        multi: true,
        upsert: false,
        strict: false,
        bypass_timestamps: false,
        bypass_validation: false,
        deadline: None,
    }
    .prepare(&fixture.store, &fixture.store.expression_context())
    .unwrap();
    let mut cursor = fixture
        .store
        .transaction(&mut fixture.worker, |tx| prepared.write_cursor(tx))
        .unwrap();
    let mut count = 0;
    while let Some(applied) = prepared
        .update_multi(&fixture.store, &mut fixture.worker, &mut cursor, false)
        .unwrap()
    {
        assert!(applied.matched && applied.modified);
        count += 1;
        assert!(count <= 8, "an indexed record was updated twice");
        if count == 1 {
            fixture.set(0, doc! {"n": 100});
        }
    }
    assert_eq!(count, 8);
    fixture
        .store
        .transaction(&mut fixture.worker, |tx| {
            for id in 0..8 {
                let row = tx.get("writes", "rows", &Bson::Int32(id))?.unwrap();
                assert_eq!(row.get_i32("hits"), Ok(1));
                assert_eq!(row.get_i32("n"), Ok(if id == 0 { 100 } else { id + 1 }));
            }
            Ok(())
        })
        .unwrap();
}

#[test]
fn writes_reject_collection_or_selected_index_replacement() {
    for drop_collection in [false, true] {
        let mut fixture = Fixture::new();
        let cursor = fixture.cursor(Hint::Index(Bson::String("n".into())));
        fixture
            .store
            .transaction(&mut fixture.worker, |tx| {
                if drop_collection {
                    tx.drop_collection("writes", "rows")?;
                    tx.insert("writes", "rows", &doc! {"_id": 0, "n": 0})?;
                } else {
                    tx.drop_indexes(
                        "writes",
                        "rows",
                        &crate::index_command::Selection::Name("n".into()),
                    )??;
                }
                Ok(())
            })
            .unwrap();
        if !drop_collection {
            let spec = crate::index_spec::normalize(&doc! {"key": {"n": 1}, "name": "n"}).unwrap();
            fixture
                .store
                .create_indexes(&mut fixture.worker, "writes", "rows", &[spec])
                .unwrap();
        }
        let error = fixture
            .store
            .transaction(&mut fixture.worker, |tx| {
                cursor.validate(tx, "writes", "rows")
            })
            .unwrap_err();
        assert_eq!(error.code, 175);
    }
}
