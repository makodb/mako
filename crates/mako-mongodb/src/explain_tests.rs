use super::*;

fn unhex(value: &str) -> Vec<u8> {
    value
        .as_bytes()
        .chunks_exact(2)
        .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap())
        .collect()
}

#[test]
fn ordered_envelopes_match_reference_bson() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(directory.path()).unwrap();
    let mut context = Context::new(Engine::new(store)).unwrap();
    let mut differences = Vec::new();
    let mut count = 0;
    for line in include_str!("../tests/fixtures/explain_envelope.tsv")
        .lines()
        .filter(|line| !line.starts_with('#'))
    {
        let (command, expected) = line.split_once('\t').unwrap();
        let raw = unhex(command);
        let command = crate::codec::decode(&raw).unwrap();
        let actual = context.execute_with_raw(&command, Some(&raw), false, 1);
        let expected = crate::codec::decode(&unhex(expected)).unwrap();
        if actual != expected {
            differences.push(format!(
                "case {count}: {command:?}\nactual {actual:?}\nexpected {expected:?}"
            ));
        }
        count += 1;
    }
    assert!(
        differences.is_empty(),
        "{} mismatches:\n{}",
        differences.len(),
        differences.join("\n")
    );
    assert_eq!(count, 389);
}

#[test]
fn nested_find_validation_and_echo_match_reference() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(directory.path()).unwrap();
    let mut context = Context::new(Engine::new(store)).unwrap();
    let documents: Vec<_> = (0..9).map(|id| doc! {"_id":id,"a":id%3,"b":id}).collect();
    for command in [
        doc! {"create":"empty","$db":"explain_probe"},
        doc! {"insert":"rows","documents":documents,"$db":"explain_probe"},
        doc! {"createIndexes":"rows","indexes":[{"key":{"a":1},"name":"a_1"}],"$db":"explain_probe"},
    ] {
        assert_eq!(context.execute(&command, 1).get_f64("ok"), Ok(1.0));
    }
    let mut differences = Vec::new();
    let mut count = 0;
    for line in include_str!("../tests/fixtures/explain_nested.tsv")
        .lines()
        .filter(|line| !line.starts_with('#'))
    {
        let (command, expected) = line.split_once('\t').unwrap();
        let raw = unhex(command);
        let command = crate::codec::decode(&raw).unwrap();
        let mut actual = context.execute_with_raw(&command, Some(&raw), false, 1);
        if actual.contains_key("queryPlanner") {
            actual = actual
                .into_iter()
                .filter(|(name, _)| name == "command" || name == "ok")
                .collect();
        }
        let expected = crate::codec::decode(&unhex(expected)).unwrap();
        if actual != expected {
            differences.push(format!(
                "case {count}: {command:?}\nactual {actual:?}\nexpected {expected:?}"
            ));
        }
        count += 1;
    }
    assert!(
        differences.is_empty(),
        "{} mismatches:\n{}",
        differences.len(),
        differences.join("\n")
    );
    assert_eq!(count, 770);
}

#[test]
fn explain_counts_reads_and_prior_results_without_opening_cursors() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(directory.path()).unwrap();
    let engine = Engine::new(store);
    let mut context = Context::new(Arc::clone(&engine)).unwrap();
    let documents: Vec<_> = (0..233)
        .map(|id| doc! {"_id":id,"den":if id==5 {0} else {1}})
        .collect();
    assert_eq!(
        context
            .execute(
                &doc! {"insert":"rows","documents":documents,"$db":"explain"},
                1
            )
            .get_i32("n"),
        Ok(233)
    );
    let outer = crate::explain::Execution::new();
    let predicate = doc! {"$expr":{"$divide":[1,"$den"]}};
    let planner = context.execute(&doc! {"explain":{"find":"rows","filter":predicate.clone()},"verbosity":"queryPlanner","$db":"explain"},1);
    assert_eq!(planner.get_f64("ok"), Ok(1.0), "{planner:?}");
    assert!(!planner.contains_key("executionStats"));
    assert_eq!(outer.counters().documents, 0);
    for (options, returned, documents) in [
        (doc! {"batchSize":0,"singleBatch":true}, 233, 233),
        (doc! {"skip":100,"limit":5}, 5, 105),
    ] {
        let mut nested = doc! {"find":"rows"};
        nested.extend(options);
        let reply = context.execute(&doc! {"explain":nested,"$db":"explain"}, 1);
        let stats = reply.get_document("executionStats").unwrap();
        assert_eq!(stats.get_i64("nReturned"), Ok(returned));
        assert_eq!(stats.get_i64("totalDocsExamined"), Ok(documents));
        assert_eq!(stats.get_i64("totalKeysExamined"), Ok(0));
        assert_eq!(stats.get_bool("executionSuccess"), Ok(true));
    }
    let failed = context.execute(
        &doc! {"explain":{"find":"rows","filter":predicate},"$db":"explain"},
        1,
    );
    let stats = failed.get_document("executionStats").unwrap();
    assert_eq!(stats.get_bool("executionSuccess"), Ok(false));
    assert_eq!(stats.get_i32("errorCode"), Ok(2));
    assert_eq!(stats.get_str("errorMessage"), Ok("can't $divide by zero"));
    assert_eq!(stats.get_i64("nReturned"), Ok(5));
    assert_eq!(stats.get_i64("totalDocsExamined"), Ok(6));
    assert!(engine.cursors.lock().unwrap().active.is_empty());
    assert_eq!(outer.counters().documents, 0);
    assert_eq!(outer.counters().projected, 0);
}
