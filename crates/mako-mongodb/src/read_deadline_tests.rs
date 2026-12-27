use super::*;

fn bytes(hex: &str) -> Vec<u8> {
    hex.as_bytes()
        .chunks_exact(2)
        .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap())
        .collect()
}

#[test]
fn deadline_validation_matches_reference_bson() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(directory.path()).unwrap();
    let mut context = Context::new(Engine::new(store)).unwrap();
    let fixture = include_str!("../tests/fixtures/read_deadline.tsv");
    assert_eq!(fixture.lines().count(), 222);
    for (number, row) in fixture.lines().enumerate() {
        let (command, response) = row.split_once('\t').unwrap();
        let command = crate::codec::decode(&bytes(command)).unwrap();
        let expected = crate::codec::decode(&bytes(response)).unwrap();
        assert_eq!(
            context.execute(&command, 1),
            expected,
            "fixture {number}: {command:?}"
        );
    }
}

#[test]
fn expired_processing_budget_removes_only_the_executing_cursor() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(directory.path()).unwrap();
    let engine = Engine::new(store);
    let mut context = Context::new(Arc::clone(&engine)).unwrap();
    assert_eq!(context.execute(&doc! {"insert":"rows","documents":[{"_id":1,"n":1},{"_id":2,"n":2}],"$db":"deadline"}, 1).get_i32("n"), Ok(2));
    assert_eq!(context.execute(&doc! {"createIndexes":"rows","indexes":[{"key":{"n":1},"name":"n_idx"}],"$db":"deadline"}, 1).get_f64("ok"), Ok(1.0));
    for mut command in [
        doc! {"find":"rows","batchSize":0},
        doc! {"find":"rows","batchSize":0,"hint":"_id_"},
        doc! {"find":"rows","batchSize":0,"hint":"n_idx"},
        doc! {"find":"rows","batchSize":0,"sort":{"other":1}},
        doc! {"aggregate":"rows","pipeline":[{"$group":{"_id":"$n","n":{"$sum":1}}}],"cursor":{"batchSize":0}},
        doc! {"aggregate":1,"pipeline":[{"$currentOp":{}}],"cursor":{"batchSize":0}},
    ] {
        let database = if command.get_i32("aggregate") == Ok(1) {
            "admin"
        } else {
            "deadline"
        };
        command.insert("$db", database);
        command.insert("maxTimeMS", 60_000);
        let opened = context.execute(&command, 1);
        let cursor = opened
            .get_document("cursor")
            .unwrap_or_else(|_| panic!("{opened:?}"));
        let id = cursor.get_i64("id").unwrap();
        assert_ne!(id, 0, "{command:?}");
        let collection = cursor
            .get_str("ns")
            .unwrap()
            .strip_prefix(&format!("{database}."))
            .unwrap();
        let unrelated = context.execute(&doc! {"find":"rows","batchSize":0,"$db":"deadline"}, 1);
        let other = unrelated
            .get_document("cursor")
            .unwrap()
            .get_i64("id")
            .unwrap();
        {
            let mut cursors = engine.cursors.lock().unwrap();
            let cursor = cursors.active.get_mut(&id).unwrap();
            assert!(cursor
                .remaining_time
                .is_some_and(|remaining| remaining <= Duration::from_secs(60)));
            cursor.remaining_time = Some(Duration::ZERO);
        }
        // A validation error leaves the saved budget and cursor untouched.
        let invalid = context.execute(
            &doc! {"getMore":id,"collection":collection,"maxTimeMS":0,"$db":database},
            1,
        );
        assert_eq!(invalid.get_i32("code"), Ok(2));
        assert!(engine.cursors.lock().unwrap().active.contains_key(&id));
        let more = doc! {"getMore":id,"collection":collection,"$db":database};
        let expired = context.execute(&more, 1);
        assert_eq!(expired.get_i32("code"), Ok(50));
        assert_eq!(
            expired.get_str("errmsg"),
            Ok("operation exceeded time limit")
        );
        assert_eq!(context.execute(&more, 1).get_i32("code"), Ok(43));
        let surviving = context.execute(
            &doc! {"getMore":other,"collection":"rows","$db":"deadline"},
            1,
        );
        assert_eq!(surviving.get_f64("ok"), Ok(1.0));
        assert_eq!(
            surviving
                .get_document("cursor")
                .unwrap()
                .get_array("nextBatch")
                .unwrap()
                .len(),
            2
        );
        let cursors = engine.cursors.lock().unwrap();
        assert!(cursors.active.is_empty() && cursors.pinned.is_empty());
    }
}

#[test]
fn successful_batches_deduct_processing_time_without_resetting_the_budget() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(directory.path()).unwrap();
    let engine = Engine::new(store);
    let mut context = Context::new(Arc::clone(&engine)).unwrap();
    let rows: Vec<_> = (0..10).map(|id| doc! {"_id":id}).collect();
    assert_eq!(
        context
            .execute(&doc! {"insert":"rows","documents":rows,"$db":"deadline"}, 1)
            .get_i32("n"),
        Ok(10)
    );
    for mut command in [
        doc! {"find":"rows","batchSize":0},
        doc! {"aggregate":"rows","pipeline":[],"cursor":{"batchSize":0}},
    ] {
        command.insert("maxTimeMS", 60_000);
        command.insert("$db", "deadline");
        let opened = context.execute(&command, 1);
        let id = opened
            .get_document("cursor")
            .unwrap()
            .get_i64("id")
            .unwrap();
        let mut previous = engine.cursors.lock().unwrap().active[&id]
            .remaining_time
            .unwrap();
        for _ in 0..3 {
            let reply = context.execute(
                &doc! {"getMore":id,"collection":"rows","batchSize":1,"$db":"deadline"},
                1,
            );
            assert_eq!(
                reply
                    .get_document("cursor")
                    .unwrap()
                    .get_array("nextBatch")
                    .unwrap()
                    .len(),
                1
            );
            let remaining = engine.cursors.lock().unwrap().active[&id]
                .remaining_time
                .unwrap();
            assert!(remaining > Duration::ZERO && remaining < previous);
            previous = remaining;
        }
        assert_eq!(
            context
                .execute(
                    &doc! {"killCursors":"rows","cursors":[id],"$db":"deadline"},
                    1
                )
                .get_f64("ok"),
            Ok(1.0)
        );
    }
}
