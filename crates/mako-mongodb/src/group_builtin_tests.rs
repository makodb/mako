use super::*;

fn decode(hex: &str) -> Document {
    let bytes: Vec<_> = hex
        .as_bytes()
        .chunks_exact(2)
        .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap())
        .collect();
    crate::codec::decode(&bytes).unwrap()
}

#[test]
fn group_builtin_preparation_matches_reference() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(directory.path()).unwrap();
    let mut context = Context::new(Engine::new(store)).unwrap();
    let mut previous = None;
    let mut warmed = false;
    let mut count = 0;
    for row in include_str!("../tests/fixtures/group_builtins.tsv").lines() {
        let fields: Vec<_> = row.split('\t').collect();
        assert_eq!(fields.len(), 3);
        let case: Vec<_> = fields[0]
            .split(',')
            .map(|value| value.parse::<i32>().unwrap())
            .collect();
        let group = (case[0], case[1], case[2]);
        if case[0] == 1 && !warmed {
            let reply = context.execute(
                &doc! {"insert":"rows","documents":[{"_id":1,"tick":bson::Timestamp {time:0,increment:0}}],"$db":"group_builtin_seed"},
                1,
            );
            assert_eq!(reply.get_i32("n"), Ok(1), "{reply:?}");
            let projected = context.execute(
                &doc! {"find":"rows","projection":{"t":"$$CLUSTER_TIME"},"limit":1,"$db":"group_builtin_seed"},
                1,
            );
            assert!(matches!(
                projected
                    .get_document("cursor")
                    .unwrap()
                    .get_array("firstBatch")
                    .unwrap()[0]
                    .as_document()
                    .unwrap()
                    .get("t"),
                Some(Bson::Timestamp(_))
            ));
            warmed = true;
        }
        if previous != Some(group) {
            let database = "group_builtin_probe";
            let reply = context.execute(&doc! {"dropDatabase":1,"$db":database}, 1);
            assert_eq!(reply.get_f64("ok"), Ok(1.0));
            if case[1] == 1 {
                let reply = context.execute(&doc! {"create":"base","$db":database}, 1);
                assert_eq!(reply.get_f64("ok"), Ok(1.0), "{reply:?}");
            } else if case[1] == 2 {
                let reply = context.execute(
                    &doc! {"insert":"base","documents":[{"_id":0,"v":0},{"_id":1,"v":1}],"$db":database},
                    1,
                );
                assert_eq!(reply.get_i32("n"), Ok(2), "{reply:?}");
            }
            let reply = context.execute(
                &doc! {"create":"v","viewOn":"base","pipeline":[],"$db":database},
                1,
            );
            assert_eq!(reply.get_f64("ok"), Ok(1.0), "{reply:?}");
            previous = Some(group);
        }
        let mut command = decode(fields[1]);
        command.insert("$db", "group_builtin_probe");
        let expected = decode(fields[2]);
        assert_eq!(
            context.execute(&command, 1),
            expected,
            "case {case:?}: {command:?}"
        );
        count += 1;
    }
    assert_eq!(count, 6720);
}

#[test]
fn group_builtin_error_priority_matches_reference() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(directory.path()).unwrap();
    let mut context = Context::new(Engine::new(store)).unwrap();
    let mut previous = None;
    let mut warmed = false;
    let mut count = 0;
    for row in include_str!("../tests/fixtures/group_builtin_order.tsv").lines() {
        let fields: Vec<_> = row.split('\t').collect();
        assert_eq!(fields.len(), 3);
        let case: Vec<_> = fields[0]
            .split(',')
            .map(|value| value.parse::<i32>().unwrap())
            .collect();
        if case[0] == 1 && !warmed {
            let reply = context.execute(
                &doc! {"insert":"rows","documents":[{"_id":1,"tick":bson::Timestamp {time:0,increment:0}}],"$db":"group_builtin_order_seed"},
                1,
            );
            assert_eq!(reply.get_i32("n"), Ok(1), "{reply:?}");
            warmed = true;
        }
        let group = (case[0], case[1]);
        if previous != Some(group) {
            let database = "group_builtin_order_probe";
            let reply = context.execute(&doc! {"dropDatabase":1,"$db":database}, 1);
            assert_eq!(reply.get_f64("ok"), Ok(1.0));
            if case[1] == 1 {
                let reply = context.execute(&doc! {"create":"base","$db":database}, 1);
                assert_eq!(reply.get_f64("ok"), Ok(1.0), "{reply:?}");
            } else if case[1] == 2 {
                let reply = context.execute(
                    &doc! {"insert":"base","documents":[{"_id":1}],"$db":database},
                    1,
                );
                assert_eq!(reply.get_i32("n"), Ok(1), "{reply:?}");
            }
            previous = Some(group);
        }
        let mut command = decode(fields[1]);
        command.insert("$db", "group_builtin_order_probe");
        assert_eq!(
            context.execute(&command, 1),
            decode(fields[2]),
            "case {case:?}: {command:?}"
        );
        count += 1;
    }
    assert_eq!(count, 48);
}
