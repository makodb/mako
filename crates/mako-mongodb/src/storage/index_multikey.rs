use super::*;
use crate::index_key::MultikeyPaths;

#[test]
fn wildcard_array_paths_survive_reopen_and_reset_on_rebuild() {
    fn validate_keys(store: &Store, worker: &mut Worker, expected: i32) {
        let response = store
            .validate(
                worker,
                &doc! {"validate":"rows","$db":"wild","full":true},
                None,
            )
            .unwrap();
        assert_eq!(response.get_bool("valid"), Ok(true), "{response:?}");
        assert_eq!(
            response
                .get_document("keysPerIndex")
                .unwrap()
                .get_i32("all"),
            Ok(expected)
        );
    }
    let directory = tempfile::tempdir().unwrap();
    {
        let store = Store::open(directory.path()).unwrap();
        let mut worker = store.attach_worker().unwrap();
        let spec = crate::index_spec::normalize(&doc! {"key":{"$**":1},"name":"all"}).unwrap();
        store
            .create_indexes(&mut worker, "wild", "rows", &[spec])
            .unwrap();
        let mut large = doc! {"_id":1};
        for i in 0..257 {
            large.insert(format!("field{i}"), vec![1, 1, 2]);
        }
        large.insert("long".repeat(1024), vec![3, 3, 4]);
        store
            .transaction(&mut worker, |tx| tx.insert("wild", "rows", &large))
            .unwrap();
        validate_keys(&store, &mut worker, 258 * 3);
        let failed: Result<()> = store.transaction(&mut worker, |tx| {
            tx.insert("wild", "rows", &doc! {"_id":2,"rolledBack":[1]})?;
            Err(Error::bad_value("rollback"))
        });
        assert_eq!(failed.unwrap_err().code, 2);
        validate_keys(&store, &mut worker, 258 * 3);
        store
            .transaction(&mut worker, |tx| {
                tx.delete("wild", "rows", &Bson::Int32(1))?;
                tx.insert("wild", "rows", &doc! {"_id":3,"field15":[5]})
            })
            .unwrap();
    }
    let store = Store::open(directory.path()).unwrap();
    let mut worker = store.attach_worker().unwrap();
    validate_keys(&store, &mut worker, 259);
    store.rebuild_indexes(&mut worker, "wild", "rows").unwrap();
    validate_keys(&store, &mut worker, 2);
    while store.reclaim_batch(&mut worker).unwrap() {}
    validate_keys(&store, &mut worker, 2);
}

fn paths(tx: &mut DocumentTransaction<'_>, name: &str) -> Result<Option<MultikeyPaths>> {
    let metadata = tx.metadata("multikey", "rows", false)?.unwrap();
    let index = metadata
        .indexes
        .iter()
        .find(|index| index.spec.get_str("name") == Ok(name))
        .unwrap();
    Tree::secondary(&mut tx.inner, tx.table, index.id, &index.spec, false)?.multikey_paths()
}

fn expected(fields: &[&[usize]]) -> Option<MultikeyPaths> {
    Some(
        fields
            .iter()
            .map(|field| field.iter().copied().collect())
            .collect(),
    )
}

#[test]
fn multikey_history_commits_with_keys_survives_delete_and_resets_on_recreation() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(directory.path()).unwrap();
    let mut worker = store.attach_worker().unwrap();
    let definitions = [
        doc! {"key":{"a.b":1,"a.c":-1},"name":"paths","sparse":true},
        doc! {"key":{"u":1},"name":"unique","unique":true},
    ]
    .map(|spec| crate::index_spec::normalize(&spec).unwrap());
    store
        .create_indexes(&mut worker, "multikey", "rows", &definitions)
        .unwrap();
    store
        .transaction(&mut worker, |tx| {
            tx.insert("multikey", "rows", &doc! {"_id":1,"u":1,"a":{"b":1,"c":1}})
        })
        .unwrap();
    for (document, code) in [
        (doc! {"_id":2,"u":1,"a":{"b":[2],"c":2}}, 11000),
        (doc! {"_id":2,"u":2,"a":{"b":[2],"c":[3]}}, 171),
    ] {
        assert_eq!(
            store
                .transaction(&mut worker, |tx| tx.insert("multikey", "rows", &document))
                .unwrap_err()
                .code,
            code
        );
        store
            .transaction(&mut worker, |tx| {
                assert_eq!(paths(tx, "paths")?, expected(&[&[], &[]]));
                Ok(())
            })
            .unwrap();
    }
    store
        .transaction(&mut worker, |tx| {
            tx.insert("multikey", "rows", &doc! {"_id":2,"u":2,"a":[1]})?;
            // No key survives this sparse path, but its array history is retained.
            assert_eq!(paths(tx, "paths")?, expected(&[&[0], &[0]]));
            tx.delete("multikey", "rows", &Bson::Int32(2))?;
            assert_eq!(paths(tx, "paths")?, expected(&[&[0], &[0]]));
            let update = Update::parse(
                &Bson::Document(doc! {"$set":{"a":{"b":[1],"c":1}}}),
                false,
                &[],
            )?;
            tx.update_next(
                "multikey",
                "rows",
                None,
                &Query::parse(&doc! {"_id":1})?,
                &update,
                false,
            )?;
            assert_eq!(paths(tx, "paths")?, expected(&[&[0, 1], &[0]]));
            Ok(())
        })
        .unwrap();
    drop(worker);
    drop(store);
    let store = Store::open(directory.path()).unwrap();
    let mut worker = store.attach_worker().unwrap();
    let old = store
        .transaction(&mut worker, |tx| {
            assert_eq!(paths(tx, "paths")?, expected(&[&[0, 1], &[0]]));
            let metadata = tx.metadata("multikey", "rows", false)?.unwrap();
            let old = metadata.indexes[0].id;
            tx.drop_indexes(
                "multikey",
                "rows",
                &crate::index_command::Selection::Name("paths".into()),
            )??;
            Ok(old)
        })
        .unwrap();
    store
        .create_indexes(&mut worker, "multikey", "rows", &definitions[..1])
        .unwrap();
    while store.reclaim_batch(&mut worker).unwrap() {}
    store
        .transaction(&mut worker, |tx| {
            assert_eq!(paths(tx, "paths")?, expected(&[&[1], &[]]));
            assert!(tx
                .inner
                .get(
                    tx.table,
                    &identifier_index::prefix(identifier_index::MULTIKEY_KIND, &old)
                )?
                .is_none());
            assert_eq!(paths(tx, "unique")?, expected(&[&[]]));
            Ok(())
        })
        .unwrap();
}

#[test]
fn older_secondary_trees_keep_unknown_history_until_rebuilt() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(directory.path()).unwrap();
    let mut worker = store.attach_worker().unwrap();
    let definition = crate::index_spec::normalize(&doc! {"key":{"a.b":1},"name":"paths"}).unwrap();
    store
        .transaction(&mut worker, |tx| {
            tx.insert("multikey", "rows", &doc! {"_id":1,"a":[{"b":1}]})
        })
        .unwrap();
    store
        .create_indexes(
            &mut worker,
            "multikey",
            "rows",
            std::slice::from_ref(&definition),
        )
        .unwrap();
    store
        .transaction(&mut worker, |tx| {
            assert_eq!(paths(tx, "paths")?, expected(&[&[0]]));
            let metadata = tx.metadata("multikey", "rows", false)?.unwrap();
            tx.inner.delete(
                tx.table,
                &identifier_index::prefix(identifier_index::MULTIKEY_KIND, &metadata.indexes[0].id),
            )?;
            Ok(())
        })
        .unwrap();
    drop(worker);
    drop(store);
    let store = Store::open(directory.path()).unwrap();
    let mut worker = store.attach_worker().unwrap();
    store
        .transaction(&mut worker, |tx| {
            assert_eq!(paths(tx, "paths")?, None);
            tx.insert("multikey", "rows", &doc! {"_id":2,"a":{"b":[2]}})?;
            assert_eq!(paths(tx, "paths")?, None);
            tx.drop_indexes(
                "multikey",
                "rows",
                &crate::index_command::Selection::Name("paths".into()),
            )??;
            Ok(())
        })
        .unwrap();
    store
        .create_indexes(&mut worker, "multikey", "rows", &[definition])
        .unwrap();
    store
        .transaction(&mut worker, |tx| {
            assert_eq!(paths(tx, "paths")?, expected(&[&[0, 1]]));
            Ok(())
        })
        .unwrap();
}
