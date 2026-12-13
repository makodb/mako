use super::*;

fn unhex(value: &str) -> Vec<u8> {
    value
        .as_bytes()
        .chunks_exact(2)
        .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap())
        .collect()
}

fn wrapped_hex(value: Bson) -> Bson {
    let raw = crate::codec::encode(&doc! {"value":value}).unwrap();
    Bson::String(raw.iter().map(|byte| format!("{byte:02x}")).collect())
}

fn metric(value: Bson) -> Bson {
    match value {
        Bson::Int64(value) => i32::try_from(value)
            .map(Bson::Int32)
            .unwrap_or(Bson::Int64(value)),
        value => value,
    }
}

fn stage(value: Document) -> Document {
    value
        .into_iter()
        .filter_map(|(key, value)| {
            let value = match key.as_str().expect("explain field name") {
                "executionTimeMillisEstimate" | "needYield" | "saveState" | "restoreState" => {
                    return None
                }
                "inputStage" => Bson::Document(stage(value.as_document().unwrap().clone())),
                "inputStages" => Bson::Array(
                    value
                        .as_array()
                        .unwrap()
                        .iter()
                        .map(|child| Bson::Document(stage(child.as_document().unwrap().clone())))
                        .collect(),
                ),
                "filter" | "keyPattern" | "multiKeyPaths" | "indexBounds" | "transformBy"
                | "sortPattern" => wrapped_hex(value),
                _ => metric(value),
            };
            Some((key, value))
        })
        .collect()
}

pub(super) fn normalized_for(value: Document, namespace: &str) -> Document {
    let planner = value
        .get_document("queryPlanner")
        .unwrap_or_else(|_| panic!("{value:?}"));
    assert_eq!(value.get_str("explainVersion"), Ok("1"));
    assert_eq!(planner.get_str("namespace"), Ok(namespace));
    assert_eq!(planner.get_bool("indexFilterSet"), Ok(false));
    assert!(planner.get_array("rejectedPlans").unwrap().is_empty());
    let mut result = doc! {
        "parsedQuery":wrapped_hex(planner.get("parsedQuery").unwrap().clone()),
        "winningPlan":stage(planner.get_document("winningPlan").unwrap().clone()),
        "command":wrapped_hex(value.get("command").unwrap().clone()),
    };
    if let Ok(stats) = value.get_document("executionStats") {
        let stats: Document = stats
            .clone()
            .into_iter()
            .filter_map(|(key, value)| {
                let value = match key.as_str().expect("explain field name") {
                    "executionTimeMillis" => return None,
                    "executionStages" => {
                        Bson::Document(stage(value.as_document().unwrap().clone()))
                    }
                    _ => metric(value),
                };
                Some((key, value))
            })
            .collect();
        result.insert("executionStats", stats);
    }
    result
}

fn normalized(value: Document) -> Document {
    normalized_for(value, "index_secondary_explain_probe.rows")
}

#[test]
fn single_secondary_explain_matches_reference_plans_and_work() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(directory.path()).unwrap();
    let engine = Engine::new(store);
    let mut context = Context::new(Arc::clone(&engine)).unwrap();
    let mut differences = Vec::new();
    let mut affected = std::collections::BTreeMap::<String, usize>::new();
    let mut count = 0;
    for line in include_str!("../tests/fixtures/secondary_explain.hex").lines() {
        let row = crate::codec::decode(&unhex(line)).unwrap();
        for command in row.get_array("setup").unwrap() {
            let command = command.as_document().unwrap();
            let reply = context.execute(command, 1);
            assert_eq!(reply.get_f64("ok"), Ok(1.0), "{command:?}: {reply:?}");
        }
        let command = row.get_document("command").unwrap();
        let outer = crate::explain::Execution::new();
        let actual = normalized(context.execute(command, 1));
        assert_eq!(outer.counters().keys, 0);
        assert_eq!(outer.counters().documents, 0);
        let expected = row.get_document("expected").unwrap();
        if &actual != expected {
            let case = row.get_array("case").unwrap();
            let key = format!("{:?}", &case[..4]);
            *affected.entry(key).or_default() += 1;
            differences.push(format!(
                "case {:?}:\nactual {actual:?}\nexpected {expected:?}",
                row.get_array("case").unwrap()
            ));
        }
        assert!(engine.cursors.lock().unwrap().active.is_empty());
        count += 1;
    }
    assert_eq!(count, 3456);
    assert!(
        differences.is_empty(),
        "{} differences ({affected:?}):\n{}",
        differences.len(),
        differences
            .iter()
            .take(8)
            .cloned()
            .collect::<Vec<_>>()
            .join("\n")
    );
}
