use super::*;

fn unhex(value: &str) -> Vec<u8> {
    value
        .as_bytes()
        .chunks_exact(2)
        .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap())
        .collect()
}

fn sorted(value: Document) -> Document {
    let mut fields: Vec<_> = value.into_iter().collect();
    fields.sort_by(|left, right| left.0.cmp(&right.0));
    fields.into_iter().collect()
}

fn canonical_reply(mut value: Document) -> String {
    if let Some(Bson::Document(mut cursor)) = value.remove("cursor") {
        let id = cursor.get_i64("id").unwrap();
        cursor.insert("id", i64::from(id != 0));
        value.insert("cursor", sorted(cursor));
    }
    crate::codec::encode(&sorted(value))
        .unwrap()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

fn replay(fixture: &str, explain: bool, memory: bool) {
    let directory = tempfile::tempdir().unwrap();
    let store = if memory {
        Store::in_memory().unwrap()
    } else {
        Store::open(directory.path()).unwrap()
    };
    let engine = Engine::new(store);
    let mut context = Context::new(Arc::clone(&engine)).unwrap();
    let mut differences = Vec::new();
    let mut count = 0;
    for line in fixture.lines() {
        let row = crate::codec::decode(&unhex(line)).unwrap();
        for command in row.get_array("setup").unwrap() {
            let command = command.as_document().unwrap();
            let reply = context.execute(command, 1);
            assert_eq!(reply.get_f64("ok"), Ok(1.0), "{command:?}: {reply:?}");
        }
        let command = row
            .get_document(if explain { "command" } else { "find" })
            .unwrap();
        let outer = crate::explain::Execution::new();
        let reply = context.execute(command, 1);
        let actual = if explain {
            assert_eq!(outer.counters().keys, 0);
            assert_eq!(outer.counters().documents, 0);
            Bson::Document(super::secondary_explain_tests::normalized_for(
                reply,
                "index_merge_explain_probe.rows",
            ))
        } else {
            Bson::String(canonical_reply(reply))
        };
        let expected = row
            .get(if explain { "expected" } else { "expected_find" })
            .unwrap();
        if &actual != expected {
            differences.push(format!(
                "case {:?}:\nactual {actual:?}\nexpected {expected:?}",
                row.get_array("case").unwrap()
            ));
        }
        assert!(engine.cursors.lock().unwrap().active.is_empty());
        count += 1;
    }
    assert_eq!(count, 1944);
    assert!(
        differences.is_empty(),
        "{} differences:\n{}",
        differences.len(),
        differences
            .iter()
            .take(8)
            .cloned()
            .collect::<Vec<_>>()
            .join("\n")
    );
}

#[test]
fn merged_find_preserves_reference_branch_ties_and_pagination() {
    replay(
        include_str!("../tests/fixtures/merge_explain.hex"),
        false,
        false,
    );
}

#[test]
fn merged_explain_matches_reference_plans_and_branch_work() {
    replay(
        include_str!("../tests/fixtures/merge_explain.hex"),
        true,
        false,
    );
}

#[test]
fn merged_find_in_memory_matches_reference() {
    replay(
        include_str!("../tests/fixtures/merge_explain.hex"),
        false,
        true,
    );
}

#[test]
fn merged_explain_in_memory_matches_reference() {
    replay(
        include_str!("../tests/fixtures/merge_explain.hex"),
        true,
        true,
    );
}
