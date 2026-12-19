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
    for filter in [
        doc! {"_id":{"$eq":3}},
        doc! {"$and":[{"_id":3}]},
        doc! {"$or":[{"_id":3}]},
        doc! {"_id":{"$in":[3]}},
    ] {
        let reply = context.execute(
            &doc! {"explain":{"find":"rows","filter":filter.clone()},"$db":"explain"},
            1,
        );
        let stats = reply.get_document("executionStats").unwrap();
        assert_eq!(
            stats
                .get_document("executionStages")
                .unwrap()
                .get_str("stage"),
            Ok("EXPRESS_IXSCAN")
        );
        // MongoDB emits BSON int32 for small counters on these plans.
        assert_eq!(stats.get_i32("nReturned"), Ok(1));
        assert_eq!(stats.get_i32("totalDocsExamined"), Ok(1));
        assert_eq!(stats.get_i32("totalKeysExamined"), Ok(1));
        let projected = context.execute(
            &doc! {"explain":{"find":"rows","filter":filter,
            "projection":{"_id":0,"den":1}},"$db":"explain"},
            1,
        );
        let stats = projected.get_document("executionStats").unwrap();
        let fetch = stats
            .get_document("executionStages")
            .unwrap()
            .get_document("inputStage")
            .unwrap();
        assert_eq!(fetch.get_str("stage"), Ok("FETCH"));
        assert_eq!(fetch.get_i32("docsExamined"), Ok(1));
        assert_eq!(
            fetch.get_document("inputStage").unwrap().get_str("stage"),
            Ok("IXSCAN")
        );
        assert_eq!(
            fetch
                .get_document("inputStage")
                .unwrap()
                .get_i32("keysExamined"),
            Ok(1)
        );
    }
    assert!(engine.cursors.lock().unwrap().active.is_empty());
    assert_eq!(outer.counters().documents, 0);
}

#[test]
fn identifier_explain_scans_bounds_and_consumes_skipped_points() {
    let directory = tempfile::tempdir().unwrap();
    let engine = Engine::new(Store::open(directory.path()).unwrap());
    let mut context = Context::new(Arc::clone(&engine)).unwrap();
    let documents: Vec<_> = (0..11).map(|id| doc! {"_id":id,"a":id%4}).collect();
    assert_eq!(
        context
            .execute(
                &doc! {"insert":"rows","documents":documents,"$db":"explain"},
                1
            )
            .get_i32("n"),
        Ok(11)
    );
    let outer = crate::explain::Execution::new();
    for (options, returned, documents, keys, interval, direction) in [
        (
            doc! {"hint":"_id_"},
            11,
            11,
            11,
            "[MinKey, MaxKey]",
            "forward",
        ),
        (
            doc! {"filter":{"_id":{"$eq":3}},"skip":1},
            0,
            0,
            1,
            "[3, 3]",
            "forward",
        ),
        (
            doc! {"filter":{"_id":{"$gt":3,"$lt":10}},"hint":"_id_"},
            6,
            6,
            6,
            "(3, 10)",
            "forward",
        ),
        (
            doc! {"filter":{"_id":{"$gte":3,"$lte":10}},"sort":{"_id":-1},"skip":2,"limit":3},
            3,
            3,
            5,
            "[10, 3]",
            "backward",
        ),
        (
            doc! {"filter":{"_id":{"$gte":3},"a":2},"hint":"_id_"},
            2,
            8,
            8,
            "[3, inf.0]",
            "forward",
        ),
    ] {
        let mut nested = doc! {"find":"rows"};
        nested.extend(options);
        let planner = context.execute(
            &doc! {"explain":nested.clone(),"verbosity":"queryPlanner","$db":"explain"},
            1,
        );
        assert_eq!(planner.get_f64("ok"), Ok(1.0), "{planner:?}");
        assert_eq!(outer.counters().documents, 0);
        assert_eq!(outer.counters().keys, 0);
        let reply = context.execute(
            &doc! {"explain":nested,"verbosity":"executionStats","$db":"explain"},
            1,
        );
        let stats = reply.get_document("executionStats").unwrap();
        assert_eq!(stats.get_i64("nReturned"), Ok(returned), "{reply:?}");
        assert_eq!(
            stats.get_i64("totalDocsExamined"),
            Ok(documents),
            "{reply:?}"
        );
        assert_eq!(stats.get_i64("totalKeysExamined"), Ok(keys), "{reply:?}");
        let mut stage = stats.get_document("executionStages").unwrap();
        while let Ok(child) = stage.get_document("inputStage") {
            stage = child;
        }
        assert_eq!(stage.get_str("stage"), Ok("IXSCAN"));
        assert_eq!(stage.get_str("direction"), Ok(direction));
        assert_eq!(
            stage
                .get_document("indexBounds")
                .unwrap()
                .get_array("_id")
                .unwrap(),
            &vec![Bson::String(interval.into())]
        );
    }
    assert!(engine.cursors.lock().unwrap().active.is_empty());
    assert_eq!(outer.counters().documents, 0);
    assert_eq!(outer.counters().keys, 0);
}

#[test]
fn blocking_sort_counts_input_output_and_early_failures() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(directory.path()).unwrap();
    let engine = Engine::new(store);
    let mut context = Context::new(Arc::clone(&engine)).unwrap();
    let documents: Vec<_> = (0..233).map(|id| doc! {"_id":id,"a":id%4}).collect();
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
    let nested = doc! {"find":"rows","sort":{"a":1},"hint":{"$natural":1},"skip":2,"limit":3,"projection":{"_id":0,"a":1}};
    let planner = context.execute(
        &doc! {"explain":nested.clone(),"verbosity":"queryPlanner","$db":"explain"},
        1,
    );
    assert_eq!(planner.get_f64("ok"), Ok(1.0), "{planner:?}");
    assert_eq!(outer.counters().documents, 0);
    let result = context.execute(&doc! {"explain":nested,"$db":"explain"}, 1);
    let stats = result.get_document("executionStats").unwrap();
    assert_eq!(stats.get_i64("totalDocsExamined"), Ok(233));
    assert_eq!(stats.get_i64("nReturned"), Ok(3));
    let projection = stats.get_document("executionStages").unwrap();
    let skip = projection.get_document("inputStage").unwrap();
    let sort = skip.get_document("inputStage").unwrap();
    assert_eq!(sort.get_str("stage"), Ok("SORT"));
    assert_eq!(sort.get_i64("limitAmount"), Ok(5));
    assert_eq!(sort.get_i64("nReturned"), Ok(5));
    assert_eq!(sort.get_bool("usedDisk"), Ok(false));
    assert_eq!(
        sort.get_document("inputStage")
            .unwrap()
            .get_i64("nReturned"),
        Ok(233)
    );
    let early = context.execute(
        &doc! {"explain":{"find":"rows","sort":{"a":1,"_id":1},
        "hint":{"$natural":1},"skip":2,"projection":{"a":1,"_id":1}},"$db":"explain"},
        1,
    );
    let stats = early.get_document("executionStats").unwrap();
    assert_eq!(stats.get_i64("nReturned"), Ok(231));
    let sort = stats
        .get_document("executionStages")
        .unwrap()
        .get_document("inputStage")
        .unwrap();
    let projection = sort.get_document("inputStage").unwrap();
    assert_eq!(sort.get_str("stage"), Ok("SORT"));
    assert_eq!(projection.get_str("stage"), Ok("PROJECTION_DEFAULT"));
    assert_eq!(projection.get_i64("nReturned"), Ok(233));
    let failed = context.execute(
        &doc! {"explain":{"find":"rows","sort":{"a":1},"hint":{"$natural":1},
        "filter":{"$expr":{"$divide":[1,{"$subtract":["$_id",5]}]}}},"$db":"explain"},
        1,
    );
    let stats = failed.get_document("executionStats").unwrap();
    assert_eq!(stats.get_bool("executionSuccess"), Ok(false));
    assert_eq!(stats.get_i64("nReturned"), Ok(0));
    assert_eq!(stats.get_i64("totalDocsExamined"), Ok(6));
    assert_eq!(
        stats
            .get_document("executionStages")
            .unwrap()
            .get_document("inputStage")
            .unwrap()
            .get_i64("nReturned"),
        Ok(5)
    );
    assert_eq!(outer.counters().documents, 0);
    assert_eq!(outer.counters().sorted, 0);
    assert!(engine.cursors.lock().unwrap().active.is_empty());
}
