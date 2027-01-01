use super::*;

#[path = "accepted_replay_tests.rs"]
mod accepted;
#[path = "replay_diff.rs"]
mod replay_diff;

const UNION: &str = "union_with.hex";
const REDACT: &str = "redact.hex";
const SAMPLE: &str = "sample.hex";
const METADATA: &str = "metadata.hex";
const STATS: &str = "coll_stats_stage.hex";
const GRAPH: &str = "graph_lookup.hex";
const OUT: &str = "out.hex";
const MERGE: &str = "merge.hex";
const BUCKET_AUTO: &str = "bucket_auto.hex";
const FILL: &str = "fill.hex";
const WINDOW: &str = "window.hex";
const SHIFT: &str = "shift.hex";
const MOVING_AVERAGE: &str = "moving_average.hex";
const WINDOW_SELECTION: &str = "window_selection.hex";
const RANGE_WINDOW: &str = "range_window.hex";
const WINDOW_STATISTICS: &str = "window_statistics.hex";
const WINDOW_COVARIANCE: &str = "window_covariance.hex";
const WINDOW_CALCULUS: &str = "window_calculus.hex";
const WINDOW_RANKED: &str = "window_ranked.hex";
const SORT_TIES: &str = "sort_ties.hex";
const CONVERSION_TYPES: &str = "conversion_types.hex";
const CONVERSION_ERRORS: &str = "conversion_errors.hex";
const DENSIFY: &str = "densify.hex";
const VALIDATE_METADATA: &str = "validate_metadata.hex";
const VALIDATE: &str = "validate.hex";
const CATALOG_STAGE: &str = "catalog_stage.hex";
const INDEX_STATS: &str = "index_stats.hex";
const PLAN_CACHE_STATS: &str = "plan_cache_stats.hex";
const PLAN_CACHE_FILTERS: &str = "plan_cache_filters.hex";
const QUERY_SOURCES: &str = "query_sources.hex";
const QUERY_CONTROLS: &str = "query_controls.hex";
const SPLIT_VECTOR: &str = "split_vector.hex";
const GATED_COMMANDS: &str = "gated_commands.hex";
const DB_CHECK: &str = "dbcheck.hex";
const DEPLOYMENT_STAGES: &str = "deployment_stages.hex";
const SEARCH_INDEXES: &str = "search_indexes.hex";
const GEO_PREDICATES: &str = "geo_predicates.hex";
const GEO_INDEXES: &str = "geo_indexes.hex";
const NEAR_FIND: &str = "near_find.hex";
const GEO_NEAR: &str = "geo_near.hex";
const NEAR_COMMANDS: &str = "near_commands.hex";
const NEAR_OPTIONS: &str = "near_options.hex";
const TEXT_INDEXES: &str = "text_indexes.hex";
const TEXT_CATALOG: &str = "text_catalog.hex";
const TEXT_QUERY: &str = "text_query.hex";
const TEXT_LANGUAGES: &str = "text_languages.hex";
const TEXT_OPTIONS: &str = "text_options.hex";
const TEXT_AGGREGATE: &str = "text_aggregate.hex";
const TEXT_COMMANDS: &str = "text_commands.hex";
const TEXT_EXPLAIN: &str = "text_explain.hex";
const REPLICA_COMMANDS: &str = "replica_commands.hex";
const ROUTER_COMMANDS: &str = "router_commands.hex";
const DEPLOYMENT_WIRE: &str = "deployment_wire.hex";
const SHARDING_COMMANDS: &str = "sharding_commands.hex";
const COMMIT_QUORUM: &str = "commit_quorum.hex";
const REINDEX: &str = "reindex.hex";
const COMPACTION: &str = "compaction.hex";
const BACKUP_COMMANDS: &str = "backup_commands.hex";
const SERVER_ADMIN: &str = "server_admin.hex";
const SERVER_STATUS: &str = "server_status.hex";
const CLUSTER_PARAMETERS: &str = "cluster_parameters.hex";
const FEATURE_COMMANDS: &str = "feature_commands.hex";
const CAPPED_COLLECTIONS: &str = "capped_collections.hex";
const CAPPED_CONVERSION: &str = "capped_conversion.hex";
const PROFILER: &str = "profiler.hex";
const ROLE_COMMANDS: &str = "role_commands.hex";
const USER_COMMANDS: &str = "user_commands.hex";
const AUTHENTICATION: &str = "authentication.hex";
const APPLY_OPS: &str = "apply_ops.hex";
const JAVASCRIPT: &str = "javascript.hex";
const JS_ACCUMULATOR: &str = "js_accumulator.hex";
const MAP_REDUCE: &str = "map_reduce.hex";
const TAILABLE: &str = "tailable.hex";
const WILDCARD_INDEXES: &str = "wildcard_indexes.hex";
const WILDCARD_READS: &str = "wildcard_reads.hex";
const RETURN_KEYS: &str = "return_keys.hex";
const FIND_SORT_TIES: &str = "find_sort_ties.hex";
const RECORD_IDS: &str = "record_ids.hex";
const COMPETING_SORTS: &str = "competing_sorts.hex";
const FIND_METADATA: &str = "find_metadata.hex";
const AGGREGATE_METADATA: &str = "aggregate_metadata.hex";
const COLLATION_OPTIONS: &str = "collation_options.hex";
const COLLATION_READS: &str = "collation_reads.hex";
const COLLATION_COMMANDS: &str = "collation_commands.hex";
const COLLATION_RAW: &str = "collation_raw.hex";
const COLLATION_WRITES: &str = "collation_writes.hex";
const COLLATION_INDEXES: &str = "collation_indexes.hex";
const COLLATION_INDEX_READS: &str = "collation_index_reads.hex";
const COLLATION_INDEX_KEYS: &str = "collation_index_keys.hex";
const COLLATION_COLLECTIONS: &str = "collation_collections.hex";
const COLLATION_DEFAULTS: &str = "collation_defaults.hex";
const COLLATION_IDENTIFIERS: &str = "collation_identifiers.hex";
const INSERT_RESERVATIONS: &str = "insert_reservations.hex";
const IDENTIFIER_OPTIONS: &str = "identifier_options.hex";
const COLLATION_VIEWS: &str = "collation_views.hex";
const COLLATION_VIEW_READS: &str = "collation_view_reads.hex";
const COLLATION_JOINS: &str = "collation_joins.hex";
const MEMBERSHIP_HINTS: &str = "membership_hints.hex";
const COLLATION_MAP_REDUCE: &str = "collation_map_reduce.hex";
const COLLATION_OUTPUTS: &str = "collation_outputs.hex";
const COLLATION_PLAN_CACHE: &str = "collation_plan_cache.hex";
const CLUSTERED_COLLECTIONS: &str = "clustered_collections.hex";
const CLUSTERED_INDEXES: &str = "clustered_indexes.hex";
const STORAGE_CATALOG: &str = "storage_catalog.hex";
const CLUSTERED_READS: &str = "clustered_reads.hex";
const CLUSTERED_RECORD_IDS: &str = "clustered_record_ids.hex";
const CLUSTERED_CONVERSION: &str = "clustered_conversion.hex";
const CLUSTERED_WRITES: &str = "clustered_writes.hex";
const CLUSTERED_TAILABLE: &str = "clustered_tailable.hex";
const CLUSTERED_EXPLAIN: &str = "clustered_explain.hex";
const CLUSTERED_BOUNDS: &str = "clustered_bounds.hex";
const CLUSTERED_METRICS: &str = "clustered_metrics.hex";
const EXPLAIN_COUNT: &str = "explain_count.hex";
const EXPLAIN_DISTINCT: &str = "explain_distinct.hex";
const EXPLAIN_TRIALS: &str = "explain_trials.hex";
const EXPLAIN_WRITES: &str = "explain_writes.hex";
const EXPLAIN_WRITE_SORTS: &str = "explain_write_sorts.hex";
const WRITE_SELECTION: &str = "write_selection.hex";
const EXPLAIN_WRITE_OPTIONS: &str = "explain_write_options.hex";
const EXPLAIN_AGGREGATE: &str = "explain_aggregate.hex";
const EXPLAIN_AGGREGATE_SORTS: &str = "explain_aggregate_sorts.hex";
const EXPLAIN_AGGREGATE_STAGES: &str = "explain_aggregate_stages.hex";
const EXPLAIN_AGGREGATE_OPTIONS: &str = "explain_aggregate_options.hex";
const EXPLAIN_DOCUMENTS: &str = "explain_documents.hex";
const EXPLAIN_SOURCES: &str = "explain_sources.hex";
const EXPLAIN_VIEWS: &str = "explain_views.hex";
const EXPLAIN_AGGREGATE_PAIRS: &str = "explain_aggregate_pairs.hex";
const EXPLAIN_POINT_COLLATIONS: &str = "explain_point_collations.hex";
const EXPLAIN_GROUP_STAGES: &str = "explain_group_stages.hex";
const EXPLAIN_GROUPS: &str = "explain_groups.hex";
const EXPLAIN_GROUP_DISTINCT: &str = "explain_group_distinct.hex";
const GROUP_DISTINCT: &str = "group_distinct.hex";
const EXPLAIN_VIEW_READS: &str = "explain_view_reads.hex";
const DISTINCT_PATH_EXPRESSION: &str = "distinct_path_expression.hex";
const EXPLAIN_GROUP_TRIALS: &str = "explain_group_trials.hex";
const EXPLAIN_MAP_REDUCE: &str = "explain_map_reduce.hex";
const EXPLAIN_POINT_PROJECTIONS: &str = "explain_point_projections.hex";
const EXPLAIN_CLUSTERED_TRIALS: &str = "explain_clustered_trials.hex";
const EXPLAIN_COLLATION_BOUNDS: &str = "explain_collation_bounds.hex";
const EXPLAIN_FIND_SCANS: &str = "explain_find_scans.hex";
const EXPLAIN_FIND_NATURAL: &str = "explain_find_natural.hex";
const EXPLAIN_FIND_TRIALS: &str = "explain_find_trials.hex";
const EXPLAIN_FIND_SORTS: &str = "explain_find_sorts.hex";
const EXPLAIN_COUNT_COLLATIONS: &str = "explain_count_collations.hex";
const EXPLAIN_FACETS: &str = "explain_facets.hex";
const EXPLAIN_GRAPH_LOOKUP: &str = "explain_graph_lookup.hex";
const EXPLAIN_UNION: &str = "explain_union.hex";
const JOIN_PAGES: &str = "join_pages.hex";
const EXPLAIN_LOOKUP: &str = "explain_lookup.hex";
const EXPLAIN_EXPRESSION_INDEXES: &str = "explain_expression_indexes.hex";
const EXPLAIN_NATIVE_LOOKUP: &str = "explain_native_lookup.hex";
const LOOKUP_JOIN_RESULTS: &str = "lookup_join_results.hex";
const EXPLAIN_BUCKET_STAGES: &str = "explain_bucket_stages.hex";
const EXPLAIN_REDACT_FILTERS: &str = "explain_redact_filters.hex";
const EXPLAIN_DENSIFY: &str = "explain_densify.hex";
const EXPLAIN_INDEX_PREDICATES: &str = "explain_index_predicates.hex";
const EXPLAIN_WINDOWS: &str = "explain_windows.hex";
const EXPLAIN_FILL: &str = "explain_fill.hex";
const WINDOW_DEMAND: &str = "window_demand.hex";
const EXPLAIN_CURSOR_BATCHES: &str = "explain_cursor_batches.hex";
const EXPLAIN_AGGREGATE_TEXT: &str = "explain_aggregate_text.hex";
const EXPLAIN_TEXT_OR: &str = "explain_text_or.hex";
const EXPLAIN_PROXIMITY: &str = "explain_proximity.hex";
const EXPLAIN_SEARCH_COMMANDS: &str = "explain_search_commands.hex";
const EXPLAIN_GEO_INDEXES: &str = "explain_geo_indexes.hex";
const GEO_INDEX_RESULTS: &str = "geo_index_results.hex";
const TIMESERIES_CATALOG: &str = "timeseries_catalog.hex";
const TIMESERIES_CHANGES: &str = "timeseries_changes.hex";
const TIMESERIES_DIAGNOSTICS: &str = "timeseries_diagnostics.hex";
const TIMESERIES_UNPACK: &str = "timeseries_unpack.hex";
const TIMESERIES_MEASUREMENTS: &str = "timeseries_measurements.hex";
const TIMESERIES_READS: &str = "timeseries_reads.hex";
const TIMESERIES_INDEXES: &str = "timeseries_indexes.hex";
const TIMESERIES_INDEX_CHANGES: &str = "timeseries_index_changes.hex";
const TIMESERIES_PARTIAL_INDEXES: &str = "timeseries_partial_indexes.hex";
const TIMESERIES_UPDATES: &str = "timeseries_updates.hex";
const TIMESERIES_DELETES: &str = "timeseries_deletes.hex";
const TIMESERIES_BULK: &str = "timeseries_bulk.hex";
const TIMESERIES_GEO_INDEXES: &str = "timeseries_geo_indexes.hex";
const TIMESERIES_GEO_NEAR: &str = "timeseries_geo_near.hex";
const TIMESERIES_GEO_READS: &str = "timeseries_geo_reads.hex";
const TIMESERIES_COUNTS: &str = "timeseries_counts.hex";
const TIMESERIES_STATS: &str = "timeseries_stats.hex";
const COLLECTION_COUNTERS: &str = "collection_counters.hex";
const TIMESERIES_OUTPUT: &str = "timeseries_output.hex";
const EXPLAIN_TIMESERIES: &str = "explain_timeseries.hex";
const TEXT_OR_RESULTS: &str = "text_or_results.hex";
const SESSION_LISTING: &str = "session_listing.hex";

// Mirror the shared portable plan fields in text_explain_cases.py. Preserve order,
// BSON number types, term lists and all key, document and rejection counts.
fn native_execution(root: &Document, logical: &Document) -> Bson {
    fn take(stage: &Document, fields: &[&str]) -> Document {
        fields
            .iter()
            .map(|k| (*k, stage.get(*k).unwrap().clone()))
            .collect()
    }
    let mut stage = Some(root);
    let mut groups = Vec::new();
    while let Some(node) = stage {
        assert!(node.get_i32("planNodeId").is_ok());
        if node.get_str("stage") == Ok("group") {
            assert!(node.get_document("expressions").is_ok());
            assert!(node.get_array("groupBySlots").is_ok());
            groups.push(take(
                node,
                &[
                    "planNodeId",
                    "nReturned",
                    "usedDisk",
                    "spills",
                    "spilledRecords",
                ],
            ));
        }
        stage = node.get_document("inputStage").ok();
    }
    let mut out = take(root, &["stage", "planNodeId", "nReturned"]);
    out.insert("groups", groups);
    if matches!(root.get_str("stage"), Ok("mkobj" | "mkbson")) {
        let mut join = root.get_document("inputStage").unwrap();
        if join.get_str("stage") == Ok("project") {
            join = join.get_document("inputStage").unwrap();
        }
        if matches!(join.get_str("stage"), Ok("nlj" | "hash_lookup"))
            && join.get_i32("planNodeId") == root.get_i32("planNodeId")
        {
            let mut work = take(
                join,
                &[
                    "stage",
                    "totalDocsExamined",
                    "totalKeysExamined",
                    "collectionScans",
                    "collectionSeeks",
                    "indexScans",
                    "indexSeeks",
                    "indexesUsed",
                ],
            );
            if join.get_str("stage") == Ok("hash_lookup") {
                work.extend(take(
                    join,
                    &["usedDisk", "spilledRecords", "spilledBytesApprox"],
                ));
            }
            out.insert("lookup", work);
        }
    }
    let mut source = logical;
    while source.get_str("stage") != Ok("TEXT_MATCH") {
        if source.get_str("stage") == Ok("OR")
            && source.get_array("inputStages").is_ok_and(|inputs| {
                inputs.iter().filter_map(Bson::as_document).any(|node| {
                    node.get_str("stage") == Ok("TEXT_MATCH")
                        || node
                            .get_document("inputStage")
                            .is_ok_and(|s| s.get_str("stage") == Ok("TEXT_MATCH"))
                })
            })
        {
            break;
        }
        let Ok(input) = source.get_document("inputStage") else {
            return Bson::Document(out);
        };
        source = input;
    }
    fn text_work(node: &Document, visits: &mut Vec<Document>) {
        let fields = [
            "stage",
            "planNodeId",
            "nReturned",
            "numTested",
            "dupsTested",
            "dupsDropped",
            "indexName",
            "keysExamined",
            "seeks",
            "totalDocsExamined",
            "totalKeysExamined",
            "collectionSeeks",
            "indexSeeks",
            "indexesUsed",
        ];
        visits.push(
            fields
                .into_iter()
                .filter_map(|key| node.get(key).map(|v| (key, v.clone())))
                .collect(),
        );
        for key in ["inputStage", "outerStage"] {
            if let Ok(child) = node.get_document(key) {
                text_work(child, visits);
            }
        }
        if let Ok(branches) = node.get_array("inputStages") {
            for child in branches {
                text_work(child.as_document().unwrap(), visits);
            }
        }
    }
    let mut input = root;
    while !matches!(input.get_str("stage"), Ok("filter" | "nlj" | "unique")) {
        input = input.get_document("inputStage").unwrap();
    }
    let mut visits = Vec::new();
    text_work(input, &mut visits);
    out.insert("text", visits);
    Bson::Document(out)
}

// The native covering can split the same region into different ranges.
// Match each range to the common plan shape and verify all work totals.
fn proximity_ranges(mut root: &mut Document) -> Option<(i64, i64)> {
    fn count(node: &Document, name: &str) -> i64 {
        match node.get(name) {
            Some(Bson::Int64(n)) if *n >= 0 => *n,
            Some(Bson::Int32(n)) if *n >= 0 => i64::from(*n),
            _ => panic!("invalid counter {name}"),
        }
    }
    let (mut keys, mut docs) = (0, 0);
    while !matches!(
        root.get_str("stage"),
        Ok("GEO_NEAR_2D" | "GEO_NEAR_2DSPHERE")
    ) {
        if root.contains_key("docsExamined") {
            docs += count(root, "docsExamined");
        }
        root = root.get_document_mut("inputStage").ok()?;
    }
    let mut shape = None;
    let children = match root.remove("inputStages") {
        Some(Bson::Array(children)) => children,
        _ => root.remove("inputStage").into_iter().collect(),
    };
    for entry in children {
        let fetch = entry.as_document().unwrap();
        assert_eq!(fetch.get_str("stage").unwrap(), "FETCH");
        let scan = fetch.get_document("inputStage").unwrap();
        assert_eq!(scan.get_str("stage").unwrap(), "IXSCAN");
        assert!(scan
            .get_document("indexBounds")
            .unwrap()
            .keys()
            .eq(scan.get_document("keyPattern").unwrap().keys()));
        let mut fields: Document = [
            "stage",
            "keyPattern",
            "indexName",
            "isMultiKey",
            "multiKeyPaths",
            "isUnique",
            "isSparse",
            "isPartial",
            "indexVersion",
            "direction",
            "filter",
        ]
        .into_iter()
        .filter_map(|k| scan.get(k).map(|v| (k, v.clone())))
        .collect();
        let pattern = scan.get_document("keyPattern").unwrap();
        let ordinary: Document = scan
            .get_document("indexBounds")
            .unwrap()
            .iter()
            .filter(|(key, _)| !matches!(pattern.get_str(*key), Ok("2d" | "2dsphere")))
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        if !ordinary.is_empty() {
            fields.insert("indexBounds", ordinary);
        }
        let mut current = bson::doc! {"stage":"FETCH","inputStage":fields};
        if let Some(filter) = fetch.get("filter") {
            current.insert("filter", filter.clone());
        }
        assert!(shape.as_ref().is_none_or(|s| s == &current));
        shape = Some(current);
        if root.contains_key("nReturned") {
            assert!(count(scan, "keysExamined") >= count(scan, "nReturned"));
            assert!(count(fetch, "docsExamined") >= count(fetch, "nReturned"));
            count(scan, "seeks");
            keys += count(scan, "keysExamined");
            docs += count(fetch, "docsExamined");
        }
    }
    if let Some(shape) = shape {
        root.insert("inputStage", shape);
    }
    Some((keys, docs))
}

fn explain_result(reply: &Document) -> Document {
    fn stage(node: &Document) -> Bson {
        let mut output = Document::new();
        for (key, value) in node {
            let value = match key.as_str() {
                Some(
                    "executionTimeMillisEstimate"
                    | "works"
                    | "advanced"
                    | "needTime"
                    | "needYield"
                    | "saveState"
                    | "restoreState"
                    | "totalDataSizeSorted"
                    | "spilledDataStorageSize",
                ) => continue,
                Some("inputStage") => stage(value.as_document().unwrap()),
                Some("inputStages") => Bson::Array(
                    value
                        .as_array()
                        .unwrap()
                        .iter()
                        .map(|child| stage(child.as_document().unwrap()))
                        .collect(),
                ),
                _ => value.clone(),
            };
            output.insert(key, value);
        }
        Bson::Document(output)
    }
    let planner = reply.get_document("queryPlanner").unwrap();
    let mut result = Document::new();
    if let Ok(command) = reply.get_document("command") {
        if matches!(
            command.keys().next().and_then(|k| k.as_str()),
            Some("update" | "delete" | "findAndModify" | "findandmodify")
        ) {
            result.insert("command", command.clone());
        }
    }
    if let Ok(query) = planner.get_document("parsedQuery") {
        result.insert("parsedQuery", query.clone());
    }
    let winner = planner.get_document("winningPlan").unwrap();
    let native = winner.contains_key("queryPlan");
    if native {
        let slots = winner.get_document("slotBasedPlan").unwrap();
        assert!(slots.get_str("slots").is_ok());
        assert!(!slots.get_str("stages").unwrap().trim().is_empty());
        let mut plan = winner.clone();
        plan.remove("slotBasedPlan");
        result.insert("winningPlan", plan);
    } else {
        result.insert("winningPlan", stage(winner));
    }
    if let Ok(plans) = planner.get_array("rejectedPlans") {
        if !plans.is_empty() {
            result.insert(
                "rejectedPlans",
                Bson::Array(
                    plans
                        .iter()
                        .map(|plan| stage(plan.as_document().unwrap()))
                        .collect(),
                ),
            );
        }
    }
    if let Ok(execution) = reply.get_document("executionStats") {
        if execution.get_bool("executionSuccess") == Ok(false) {
            for key in ["executionSuccess", "errorCode", "errorMessage", "failed"] {
                if let Some(value) = execution.get(key) {
                    result.insert(key, value.clone());
                }
            }
        }
        for field in ["nReturned", "totalKeysExamined", "totalDocsExamined"] {
            result.insert(field, execution.get(field).unwrap().clone());
        }
        let root = execution.get_document("executionStages").unwrap();
        result.insert(
            "executionStages",
            if native {
                native_execution(root, winner.get_document("queryPlan").unwrap())
            } else {
                stage(root)
            },
        );
        if let Ok(trials) = execution.get_array("allPlansExecution") {
            if !trials.is_empty() {
                let plans = trials
                    .iter()
                    .map(|value| {
                        let t = value.as_document().unwrap();
                        let mut out = Document::new();
                        for field in [
                            "nReturned",
                            "totalKeysExamined",
                            "totalDocsExamined",
                            "score",
                        ] {
                            out.insert(field, t.get(field).unwrap().clone());
                        }
                        out.insert(
                            "executionStages",
                            stage(t.get_document("executionStages").unwrap()),
                        );
                        Bson::Document(out)
                    })
                    .collect();
                result.insert("allPlansExecution", Bson::Array(plans));
            }
        }
    }
    if let Ok(optimized) = planner.get_bool("optimizedPipeline") {
        result.insert("optimizedPipeline", optimized);
        result.insert("command", reply.get_document("command").unwrap().clone());
    }
    if proximity_ranges(result.get_document_mut("winningPlan").unwrap()).is_some() {
        if let Ok(stages) = result.get_document_mut("executionStages") {
            let (keys, docs) = proximity_ranges(stages).unwrap();
            assert_eq!(
                result.remove("totalKeysExamined"),
                Some(crate::explain::read::number(keys as u64))
            );
            assert_eq!(
                result.remove("totalDocsExamined"),
                Some(crate::explain::read::number(docs as u64))
            );
        }
    }
    result
}

fn observe_frame(context: &mut Context, frame: &[u8]) -> Document {
    let request = crate::wire::decode(frame).unwrap();
    let reply = match &request.command_error {
        Some(error) => error.response(),
        None => context.execute_with_raw(
            &request.command,
            request.ordered_command.as_deref(),
            request.has_document_sequences,
            1,
        ),
    };
    let mut response = Vec::new();
    crate::wire::write_response(&mut response, &request, 1, &reply).unwrap();
    if response.is_empty() {
        return Document::new();
    }
    let int = |offset| i32::from_le_bytes(response[offset..offset + 4].try_into().unwrap());
    assert_eq!(int(0) as usize, response.len());
    assert_eq!(int(12), crate::wire::OP_MSG);
    assert_eq!(response[20], 0);
    let end = response.len() - if request.checksum { 4 } else { 0 };
    bson::doc! {"responseTo":int(8), "flags":int(16), "body":crate::codec::decode(&response[21..end]).unwrap()}
}

fn observe_steps(
    context: &mut Context,
    command: &Document,
    steps: &[Bson],
    mut reply: Document,
) -> Document {
    let db = command.get_str("$db").unwrap();
    let name = if command.contains_key("bulkWrite") {
        "$cmd.bulkWrite"
    } else {
        command.get_str("find").unwrap()
    };
    let id = reply
        .get_document("cursor")
        .ok()
        .and_then(|d| d.get_i64("id").ok())
        .unwrap_or(0);
    let mut replies = Vec::new();
    let mut steps = steps.iter();
    loop {
        let open = if let Ok(cursor) = reply.get_document_mut("cursor") {
            let current = cursor.get_i64("id").unwrap();
            if current != 0 {
                assert_eq!(current, id);
                cursor.insert("id", 1i64);
            }
            current != 0
        } else {
            false
        };
        replies.push(reply);
        if !open {
            break;
        }
        let Some(step) = steps.next() else {
            break;
        };
        let step = step.as_document().unwrap();
        for item in step.get_array("changes").unwrap() {
            let changed = context.execute(item.as_document().unwrap(), 1);
            assert_eq!(changed.get_f64("ok"), Ok(1.0), "{item:?}: {changed:?}");
            assert!(
                !changed.contains_key("writeErrors"),
                "{item:?}: {changed:?}"
            );
        }
        let mut next = bson::doc! {"getMore":id,"collection":name,"$db":db};
        next.extend(step.get_document("options").unwrap().clone());
        reply = context.execute(&next, 1);
    }
    if id != 0 {
        let killed = context.execute(&bson::doc! {"killCursors":name,"cursors":[id],"$db":db}, 1);
        assert_eq!(killed.get_f64("ok"), Ok(1.0));
    }
    bson::doc! {"replies":replies}
}

// Keep the BSON types and field order used by clustered_metrics_cases.py.
// Physical storage and the clock are local. Validate UUIDs against this
// engine's catalog before removing them from the portable comparison.
fn normalize_metrics(context: &mut Context, command: &Document, reply: &mut Document) {
    if reply.get_f64("ok") != Ok(1.0) {
        return;
    }
    if reply.contains_key("uuids") {
        assert!(!reply.get_str("host").unwrap().is_empty());
        assert!(reply.get_i32("timeMillis").unwrap() >= 0);
        let list = context.execute(
            &bson::doc! {"listCollections":1,"$db":command.get_str("$db").unwrap()},
            1,
        );
        let entries = list
            .get_document("cursor")
            .unwrap()
            .get_array("firstBatch")
            .unwrap();
        let identifiers = reply.get_document("uuids").unwrap();
        assert!(identifiers
            .keys()
            .eq(reply.get_document("collections").unwrap().keys()));
        let mut checked = Document::new();
        for (name, uuid) in identifiers {
            let _: bson::Uuid = bson::from_bson(uuid.clone()).unwrap();
            let row = entries
                .iter()
                .filter_map(Bson::as_document)
                .find(|row| row.get_str("name").ok() == name.as_str())
                .unwrap();
            assert_eq!(Some(uuid), row.get_document("info").unwrap().get("uuid"));
            checked.insert(name, true);
        }
        reply.insert("uuids", checked);
        reply.insert("host", "<host>");
        reply.insert("timeMillis", 0);
    } else if reply.contains_key("numObjects") {
        assert!(reply.get_i64("millis").unwrap() >= 0);
        reply.insert("millis", 0i64);
    } else if reply.contains_key("db") {
        // The in-memory adapter has no filesystem and reports the two
        // unavailable values together. Driver comparisons check disk totals.
        let no_filesystem =
            reply.get_f64("fsUsedSize") == Ok(-1.0) && reply.get_f64("fsTotalSize") == Ok(-1.0);
        for key in [
            "storageSize",
            "freeStorageSize",
            "indexSize",
            "indexFreeStorageSize",
            "totalSize",
            "totalFreeStorageSize",
            "fsUsedSize",
            "fsTotalSize",
        ] {
            if reply.contains_key(key) {
                let value = reply.get_f64(key).unwrap();
                assert!(
                    (no_filesystem && matches!(key, "fsUsedSize" | "fsTotalSize"))
                        || (value.is_finite() && value >= 0.0)
                );
                reply.insert(key, 0.0);
            }
        }
    } else if reply.contains_key("indexSizes") {
        reply.remove("wiredTiger");
        assert!(reply.get_document("indexDetails").is_ok());
        reply.insert("indexDetails", Document::new());
        let mut indexes = Document::new();
        for (name, value) in reply.get_document("indexSizes").unwrap() {
            assert!(matches!(value, Bson::Int32(0..) | Bson::Int64(0..)));
            indexes.insert(name, 0);
        }
        reply.insert("indexSizes", indexes);
        for key in [
            "storageSize",
            "freeStorageSize",
            "totalIndexSize",
            "totalSize",
        ] {
            if let Some(value) = reply.get(key) {
                assert!(matches!(value, Bson::Int32(0..) | Bson::Int64(0..)));
                reply.insert(key, 0);
            }
        }
    }
}

fn normalize_explain_stage(stage: &mut Document) {
    if let Ok(branches) = stage
        .get_document_mut("$_internalUnpackBucket")
        .and_then(|u| u.get_document_mut("eventFilter"))
        .and_then(|filter| filter.get_array_mut("$or"))
    {
        branches.sort_by_key(|branch| branch.as_document().and_then(|d| d.keys().next()).cloned());
    }
    if let Ok(union) = stage.get_document_mut("$unionWith") {
        for nested in union.get_array_mut("pipeline").unwrap() {
            normalize_explain_stage(nested.as_document_mut().unwrap());
        }
    }
    if let Ok(facet) = stage.get_document_mut("$facet") {
        for (_, branch) in facet.iter_mut() {
            for nested in branch.as_array_mut().unwrap() {
                normalize_explain_stage(nested.as_document_mut().unwrap());
            }
        }
    }
    if let Ok(cursor) = stage.get_document_mut("$cursor") {
        *cursor = explain_result(cursor);
    }
    if let Ok(cursor) = stage.get_document_mut("$geoNearCursor") {
        *cursor = explain_result(cursor);
    }
    stage.remove("executionTimeMillisEstimate");
    if stage.contains_key("$_internalSetWindowFields") && stage.contains_key("nReturned") {
        let output = stage
            .get_document("$_internalSetWindowFields")
            .unwrap()
            .get_document("output")
            .unwrap();
        let usage = stage.get_document("maxFunctionMemoryUsageBytes").unwrap();
        let total = stage.get_i64("maxTotalMemoryUsageBytes").unwrap();
        assert!(total >= 0 && usage.len() == output.len());
        for name in output.keys() {
            assert!((0..=total).contains(&usage.get_i64(name).unwrap()));
        }
        assert!(stage.get_bool("usedDisk").is_ok());
        stage.remove("maxFunctionMemoryUsageBytes");
        stage.remove("maxTotalMemoryUsageBytes");
    }
    if stage.contains_key("$sort") && stage.contains_key("nReturned") {
        stage.remove("totalDataSizeSortedBytesEstimate");
        stage.remove("spilledDataStorageSize");
    }
    if stage.contains_key("$group") && stage.contains_key("nReturned") {
        let usage = stage
            .get_document("maxAccumulatorMemoryUsageBytes")
            .unwrap();
        assert!(usage.keys().eq(stage
            .get_document("$group")
            .unwrap()
            .keys()
            .filter(|k| *k != "_id")));
        assert!(usage.values().all(|v| v.as_i64().is_some_and(|n| n >= 0)));
        assert_eq!(
            stage.get_i64("totalOutputDataSizeBytes").unwrap() > 0,
            stage.get_i64("nReturned").unwrap() > 0
        );
        stage.remove("maxAccumulatorMemoryUsageBytes");
        stage.remove("totalOutputDataSizeBytes");
    }
}

fn observe(context: &mut Context, row: &Document) -> Document {
    if let Ok(frame) = row.get_binary_generic("frame") {
        return observe_frame(context, frame);
    }
    let command = row.get_document("command").unwrap();
    let mut reply = context.execute(command, 1);
    if let Ok(steps) = row.get_array("steps") {
        return observe_steps(context, command, steps, reply);
    }
    if row.get_bool("reply") == Ok(true) {
        if row.get_bool("normalizeMetrics") == Ok(true) {
            normalize_metrics(context, command, &mut reply);
        }
        if reply.contains_key("queryPlanner")
            && row
                .get_document("expected")
                .is_ok_and(|expected| expected.contains_key("winningPlan"))
        {
            return explain_result(&reply);
        }
        if let (Ok(stages), Ok(command)) =
            (reply.get_array("stages"), reply.get_document("command"))
        {
            if matches!(reply.get_str("explainVersion"), Ok("1" | "2")) {
                let mut normalized = stages.clone();
                for stage in &mut normalized {
                    normalize_explain_stage(stage.as_document_mut().unwrap());
                }
                return bson::doc! {"stages":normalized,"command":command};
            }
        }
        if let (Ok(name), Some(uuid)) = (command.get_str("validate"), reply.get("uuid")) {
            let list = context.execute(
                &bson::doc! {
                    "listCollections":1,"filter":{"name":name},"$db":command.get_str("$db").unwrap()
                },
                1,
            );
            let row = list
                .get_document("cursor")
                .unwrap_or_else(|_| panic!("listCollections for {name}: {list:?}"))
                .get_array("firstBatch")
                .unwrap()[0]
                .as_document()
                .unwrap();
            assert_eq!(Some(uuid), row.get_document("info").unwrap().get("uuid"));
            reply.insert("uuid", bson::Uuid::from_bytes([0; 16]));
        }
        return reply;
    }
    let mut rows = Vec::new();
    let mut batches = Vec::new();
    let mut batch = "firstBatch";
    while let Ok(cursor) = reply.get_document("cursor") {
        let page = cursor.get_array(batch).unwrap();
        rows.extend_from_slice(page);
        batches.push(page.len() as i32);
        if batch == "firstBatch" {
            for item in row.get_array("between").unwrap() {
                let changed = context.execute(item.as_document().unwrap(), 1);
                assert_eq!(changed.get_f64("ok"), Ok(1.0), "{item:?}: {changed:?}");
            }
        }
        let id = cursor.get_i64("id").unwrap();
        if id == 0 {
            break;
        }
        let (db, collection) = cursor.get_str("ns").unwrap().split_once('.').unwrap();
        let mut get_more = bson::doc! {"getMore":id,"collection":collection,"batchSize":2,"$db":db};
        for key in ["apiVersion", "apiStrict", "apiDeprecationErrors"] {
            if let Some(value) = command.get(key) {
                get_more.insert(key, value.clone());
            }
        }
        reply = context.execute(&get_more, 1);
        batch = "nextBatch";
    }
    let mut actual = bson::doc! { "ok":reply.get_f64("ok").unwrap() };
    if reply.get_f64("ok") != Ok(1.0) {
        for key in ["code", "codeName", "errmsg"] {
            if let Some(value) = reply.get(key) {
                actual.insert(key, value.clone());
            }
        }
    }
    actual.insert("batches", batches);
    if row.get_bool("normalizeOutputUUID") == Ok(true) {
        let message = actual.get_str("errmsg").unwrap();
        let (before, rest) = message.split_once(".system.buckets.tmp.agg_out.").unwrap();
        let (uuid, after) = rest.split_once(" :: caused by :: ").unwrap();
        let id = bson::Uuid::parse_str(uuid).unwrap();
        assert_eq!(id.to_string(), uuid);
        assert_eq!(id.bytes()[6] >> 4, 4);
        actual.insert(
            "errmsg",
            format!("{before}.system.buckets.tmp.agg_out.<uuid> :: caused by :: {after}"),
        );
    }
    if row.get_bool("normalizeCollectionUUID") == Ok(true) {
        assert!(command.contains_key("listCollections"));
        for row in &mut rows {
            let entry = row.as_document_mut().unwrap();
            let view = matches!(entry.get_str("type"), Ok("view" | "timeseries"));
            let info = entry.get_document_mut("info").unwrap();
            if view {
                assert!(!info.contains_key("uuid"));
                continue;
            }
            let _: bson::Uuid = bson::from_bson(info.get("uuid").unwrap().clone()).unwrap();
            info.insert("uuid", bson::Uuid::from_bytes([0; 16]));
        }
    }
    actual.insert("rows", rows);
    actual
}

fn replay(store: Arc<Store>, filename: &str, count: usize) {
    let accepted = accepted::Differences::for_fixture(filename);
    if let Some(diff) = replay_rows(store, &crate::test_fixture(filename), count, accepted) {
        panic!("{filename}: {diff}");
    }
}

fn replay_rows(
    store: Arc<Store>,
    fixture: &str,
    count: usize,
    mut accepted: accepted::Differences,
) -> Option<String> {
    let engine = Engine::new(store);
    let mut context = Context::new(Arc::clone(&engine)).unwrap();
    let mut differences = Vec::new();
    let mut examples = Vec::new();
    let report = std::env::var_os("MAKO_MONGODB_REPLAY_DIFFS").is_some();
    for (index, line) in fixture.lines().enumerate() {
        assert!(line.len().is_multiple_of(2), "incomplete hex byte");
        let bytes = line
            .as_bytes()
            .chunks_exact(2)
            .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap())
            .collect::<Vec<_>>();
        let row = crate::codec::decode(&bytes).unwrap();
        let case = row.get_str("case").unwrap();
        for item in row.get_array("setup").unwrap() {
            let reply = context.execute(item.as_document().unwrap(), 1);
            assert_eq!(reply.get_f64("ok"), Ok(1.0), "{item:?}: {reply:?}");
            assert!(!reply.contains_key("writeErrors"), "{item:?}: {reply:?}");
        }
        let actual = observe(&mut context, &row);
        let expected = row.get_document("expected").unwrap();
        let encoded = crate::codec::encode(&actual)
            .unwrap_or_else(|error| panic!("{case}: invalid result {error:?} in {actual:?}"));
        if !accepted.matches(index + 1, case, expected, &encoded) {
            differences.push(case.to_owned());
            if report {
                replay_diff::report(case, &actual, expected);
            }
            if examples.len() < 5 {
                examples.push(format!("{case}: {actual:?} expected {expected:?}"));
            }
        }
        assert!(engine.cursors.lock().unwrap().active.is_empty(), "{case}");
    }
    assert_eq!(fixture.lines().count(), count);
    if let Some(unused) = accepted.unused() {
        differences.push(unused);
    }
    (!differences.is_empty()).then(|| {
        format!(
            "{} differences: {}\n{}",
            differences.len(),
            differences[..differences.len().min(100)].join(", "),
            examples.join("\n")
        )
    })
}

// Exercise the 20-level boundary on a stack matching the server workers.
fn on_worker(run: impl FnOnce() + Send + 'static) {
    std::thread::Builder::new()
        .stack_size(8 * 1024 * 1024)
        .spawn(run)
        .unwrap()
        .join()
        .unwrap();
}

#[test]
fn explain_timeseries_date_ranges_survive_restart() {
    fn run(ctx: &mut Context, mut cmd: Document) -> Document {
        cmd.insert("$db", "time_filter");
        let reply = ctx.execute(&cmd, 1);
        assert_eq!(reply.get_f64("ok"), Ok(1.0), "{cmd:?}: {reply:?}");
        assert!(!reply.contains_key("writeErrors"), "{reply:?}");
        reply
    }
    fn flag(ctx: &mut Context) -> bool {
        let reply = run(
            ctx,
            doc! {"explain":{"find":"clock","filter":{}},"verbosity":"queryPlanner"},
        );
        let pipeline = reply
            .get_document("command")
            .unwrap()
            .get_array("pipeline")
            .unwrap();
        pipeline[0]
            .as_document()
            .unwrap()
            .get_document("$_internalUnpackBucket")
            .unwrap()
            .get_bool("usesExtendedRange")
            .unwrap()
    }
    fn check(ctx: &mut Context, ms: i64, n: usize) {
        let at = bson::DateTime::from_millis(ms);
        let reply = run(ctx, doc! {"find":"clock","filter":{"at":at}});
        let docs = reply
            .get_document("cursor")
            .unwrap()
            .get_array("firstBatch")
            .unwrap();
        assert_eq!(docs.len(), n, "{ms} {docs:?}");
        for row in docs {
            assert_eq!(row.as_document().unwrap().get_datetime("at"), Ok(&at));
        }
    }
    on_worker(|| {
        let directory = tempfile::tempdir().unwrap();
        let open = || Context::new(Engine::new(Store::open(directory.path()).unwrap())).unwrap();
        let create = || doc! {"create":"clock","timeseries":{"timeField":"at","metaField":"group"}};
        let put = |ms: i64| doc! {"insert":"clock","documents":[{"_id":ms,"group":ms,"at":bson::DateTime::from_millis(ms)}]};
        let mut ctx = open();
        run(&mut ctx, create());
        for ms in [0, 1, 3_600_000, 2_147_483_648_000] {
            run(&mut ctx, put(ms));
            check(&mut ctx, ms, 1);
            assert!(!flag(&mut ctx));
        }
        drop(ctx);
        let mut ctx = open();
        assert!(!flag(&mut ctx));
        check(&mut ctx, -1, 0);
        run(&mut ctx, put(-1));
        assert!(flag(&mut ctx));
        run(&mut ctx, put(4_294_967_296_001));
        drop(ctx);
        let mut ctx = open();
        assert!(flag(&mut ctx));
        for ms in [-1, 0, 1, 3_600_000, 2_147_483_648_000, 4_294_967_296_001] {
            check(&mut ctx, ms, 1);
        }
        run(
            &mut ctx,
            doc! {"delete":"clock","deletes":[{"q":{},"limit":0}]},
        );
        assert!(flag(&mut ctx));
        run(&mut ctx, doc! {"drop":"clock"});
        run(&mut ctx, create());
        assert!(!flag(&mut ctx));
        // The first minute boundary above signed 32-bit seconds.
        run(&mut ctx, put(2_147_483_700_000));
        assert!(flag(&mut ctx));
        drop(ctx);
        let mut ctx = open();
        assert!(flag(&mut ctx));
        check(&mut ctx, 2_147_483_700_000, 1);
    });
}

#[test]
fn failed_timeseries_output_preserves_the_original_bucket_collection() {
    fn run(ctx: &mut Context, mut command: Document) -> Document {
        command.insert("$db", "export");
        let reply = ctx.execute(&command, 1);
        if command.contains_key("count") {
            assert_eq!(reply.get_i32("ok"), Ok(1), "{command:?}: {reply:?}");
        } else {
            assert_eq!(reply.get_f64("ok"), Ok(1.0), "{command:?}: {reply:?}");
        }
        assert!(!reply.contains_key("writeErrors"), "{reply:?}");
        reply
    }

    fn state(ctx: &mut Context) -> Vec<Document> {
        [
            doc! {"listCollections":1,"filter":{"name":"system.buckets.sink"}},
            doc! {"listIndexes":"sink"},
            doc! {"find":"sink","sort":{"_id":1}},
            doc! {"find":"system.buckets.sink","sort":{"_id":1}},
            doc! {"find":"system.views","filter":{"_id":"export.sink"}},
        ]
        .into_iter()
        .map(|cmd| run(ctx, cmd))
        .collect()
    }

    on_worker(|| {
        let directory = tempfile::tempdir().unwrap();
        let open = || Context::new(Engine::new(Store::open(directory.path()).unwrap())).unwrap();
        let mut ctx = open();
        let at = bson::DateTime::from_millis(1740000000000);
        let spec = doc! {"timeField":"at","metaField":"site"};
        run(&mut ctx, doc! {"create":"sink","timeseries":&spec});
        run(
            &mut ctx,
            doc! {"createIndexes":"sink","indexes":[{"name":"n","key":{"n":1}}]},
        );
        run(
            &mut ctx,
            doc! {"insert":"sink","documents":[{"_id":-1,"at":at,"site":"old","n":9}]},
        );
        run(
            &mut ctx,
            doc! {"insert":"source","documents":[{"_id":1,"at":at,"site":"fresh","n":2}]},
        );
        let before = state(&mut ctx);
        let mut invalid = spec.clone();
        invalid.insert("bucketMaxSpanSeconds", 3600);
        let write = |spec: &Document| {
            doc! {"aggregate":"source","pipeline":[{"$sort":{"_id":1}},
            {"$out":{"db":"export","coll":"sink","timeseries":spec}}],"cursor":{},"$db":"export"}
        };
        // MongoDB 8.0.38 returned 72 after replacing the bucket collection.
        // Reject this malformed interval before publishing any changes.
        let conflict = ctx.execute(&write(&invalid), 1);
        assert_eq!(conflict.get_i32("code"), Ok(72), "{conflict:?}");
        assert_eq!(state(&mut ctx), before);

        // Force at least one complete output page to be staged before the
        // last measurement fails. Both namespace and index data roll back.
        let mut docs = (2..=1001)
            .map(|i| doc! {"_id":i,"at":at,"site":"fresh","n":i})
            .collect::<Vec<_>>();
        docs.push(doc! {"_id":1002, "site":"invalid"});
        run(&mut ctx, doc! {"insert":"source","documents":docs});
        let bad_date = ctx.execute(&write(&spec), 1);
        assert_eq!(bad_date.get_i32("code"), Ok(2), "{bad_date:?}");
        assert!(bad_date
            .get_str("errmsg")
            .unwrap()
            .contains("time-series insert failed"));
        assert_eq!(state(&mut ctx), before);
        drop(ctx);
        let mut ctx = open();
        assert_eq!(state(&mut ctx), before);
        run(
            &mut ctx,
            doc! {"delete":"source","deletes":[{"q":{"_id":1002},"limit":1}]},
        );
        run(&mut ctx, write(&spec));
        assert_ne!(state(&mut ctx)[0], before[0]);
        drop(ctx);
        let mut ctx = open();
        assert_eq!(run(&mut ctx, doc! {"count":"sink"}).get_i32("n"), Ok(1001));
        assert_eq!(
            run(
                &mut ctx,
                doc! {"count":"sink","query":{"n":1001},"hint":"n"}
            )
            .get_i32("n"),
            Ok(1)
        );
    });
}

#[test]
fn time_series_collection_counters_and_namespaces_after_reopen() {
    fn stats(ctx: &mut Context) -> [i64; 4] {
        let reply = ctx.execute(
            &doc! {"aggregate":"c","cursor":{},"$db":"metrics",
            "pipeline":[{"$collStats":{"latencyStats":{},"queryExecStats":{}}}]},
            1,
        );
        let row = reply
            .get_document("cursor")
            .unwrap()
            .get_array("firstBatch")
            .unwrap()[0]
            .as_document()
            .unwrap();
        assert_eq!(row.get_str("ns"), Ok("metrics.c"));
        let fields = row.reply_fields().unwrap();
        assert_eq!(fields[0].1.as_str(), Some("metrics.system.buckets.c"));
        assert_eq!(fields[3].1.as_str(), Some("metrics.c"));
        let scans = row
            .get_document("queryExecStats")
            .unwrap()
            .get_document("collectionScans")
            .unwrap()
            .get_i64("total")
            .unwrap();
        let latency = row.get_document("latencyStats").unwrap();
        let ops = |class: &str| latency.get_document(class).unwrap().get_i64("ops").unwrap();
        [scans, ops("commands"), ops("reads"), ops("writes")]
    }
    on_worker(|| {
        let directory = tempfile::tempdir().unwrap();
        let open = || Context::new(Engine::new(Store::open(directory.path()).unwrap())).unwrap();
        let find = doc! {"find":"c","$db":"metrics"};
        {
            let mut ctx = open();
            let create = doc! {"create":"c","timeseries":{"timeField":"t"},"$db":"metrics"};
            let insert = doc! {"insert":"c","documents":[{"t":bson::DateTime::from_millis(50)}],"$db":"metrics"};
            assert_eq!(ctx.execute(&create, 1).get_f64("ok"), Ok(1.0));
            assert_eq!(ctx.execute(&insert, 1).get_i32("n"), Ok(1));
            assert_eq!(ctx.execute(&find, 1).get_f64("ok"), Ok(1.0));
            assert_eq!(stats(&mut ctx), [1, 1, 3, 1]);
        }
        let mut ctx = open();
        assert_eq!(stats(&mut ctx), [0, 0, 1, 0]);
        assert_eq!(ctx.execute(&find, 1).get_f64("ok"), Ok(1.0));
        assert_eq!(stats(&mut ctx), [1, 0, 4, 0]);
        let list = doc! {"listIndexes":"c","$db":"metrics"};
        assert_eq!(ctx.execute(&list, 1).get_f64("ok"), Ok(1.0));
        assert_eq!(stats(&mut ctx), [1, 0, 5, 0]);
    });
}

#[test]
fn timeseries_concurrent_deletes_and_updates_survive_reopen() {
    fn run(ctx: &mut Context, mut command: Document) -> Document {
        command.insert("$db", "station");
        let r = ctx.execute(&command, 1);
        assert_eq!(r.get_f64("ok"), Ok(1.0), "{command:?}: {r:?}");
        assert!(!r.contains_key("writeErrors"), "{command:?}: {r:?}");
        r
    }
    on_worker(|| {
        let directory = tempfile::tempdir().unwrap();
        let update = || {
            doc! {"update":"series","updates":[{"q":{"site.k":"x"},"multi":true,
            "u":{"$inc":{"site.v":1}}}]}
        };
        {
            let engine = Engine::new(Store::open(directory.path()).unwrap());
            let mut ctx = Context::new(Arc::clone(&engine)).unwrap();
            run(
                &mut ctx,
                doc! {"create":"series","timeseries":{"timeField":"t","metaField":"site"}},
            );
            run(
                &mut ctx,
                doc! {"createIndexes":"series","indexes":[
                {"key":{"i":1},"name":"i"},{"key":{"site.v":1},"name":"v"}]},
            );
            let docs = (0..80)
                .map(|i| {
                    doc! {"_id":i,"t":bson::DateTime::from_millis(i64::from(i)*10),
                    "site":{"k":"x","v":0},"i":i}
                })
                .collect::<Vec<_>>();
            let inserted = run(&mut ctx, doc! {"insert":"series","documents":docs});
            assert_eq!(inserted.get_i32("n"), Ok(80));

            // All four cursors initially address the same record. A stale
            // rewrite must never resurrect a deletion or lose an increment.
            let start = std::sync::Barrier::new(4);
            std::thread::scope(|scope| {
                for w in 0..4 {
                    let engine = Arc::clone(&engine);
                    let start = &start;
                    std::thread::Builder::new().stack_size(8*1024*1024)
                        .spawn_scoped(scope,move ||{
                            start.wait();
                            let mut ctx=Context::new(engine).unwrap();
                            if w<2 {
                                for _ in 0..8 {
                                    let result=run(&mut ctx,update());
                                    assert!((60..=80).contains(&result.get_i32("n").unwrap()));
                                    assert_eq!(result.get_i32("n"),result.get_i32("nModified"));
                                }
                            } else {
                                for j in 0..10 {
                                    let id=j*2+w-2;
                                    let result=run(&mut ctx,doc! {"findAndModify":"series",
                                        "query":{"i":id},"remove":true,"hint":"i","fields":{"_id":1}});
                                    assert_eq!(result.get_document("value"),Ok(&doc!{"_id":id}));
                                }
                            }
                        }).unwrap();
                }
            });
        }
        let mut ctx = Context::new(Engine::new(Store::open(directory.path()).unwrap())).unwrap();
        let found = run(
            &mut ctx,
            doc! {"find":"series","filter":{"site.v":16},"hint":"v",
            "projection":{"i":1,"_id":0},"sort":{"i":1}},
        );
        let rows = found
            .get_document("cursor")
            .unwrap()
            .get_array("firstBatch")
            .unwrap();
        assert_eq!(
            rows,
            &(20..80)
                .map(|i| Bson::Document(doc! {"i":i}))
                .collect::<Vec<_>>()
        );
        let report = run(&mut ctx, doc! {"validate":"series","full":true});
        assert_eq!(report.get_bool("valid"), Ok(true), "{report:?}");
        for (_, count) in report.get_document("keysPerIndex").unwrap() {
            assert_eq!(crate::key::numeric_i32(count).unwrap(), Some(1));
        }
        assert_eq!(run(&mut ctx, update()).get_i32("nModified"), Ok(60));
        let removed = run(
            &mut ctx,
            doc! {"delete":"series","deletes":[{"q":{"site.v":17},"limit":0}]},
        );
        assert_eq!(removed.get_i32("n"), Ok(60));
        let count = run(&mut ctx, doc! {"count":"system.buckets.series"});
        assert_eq!(count.get_i32("n"), Ok(0));
    });
}

#[test]
fn text_indexes_reopen_and_rollback() {
    on_worker(|| {
        let directory = tempfile::tempdir().unwrap();
        for step in 0..3 {
            let engine = Engine::new(Store::open(directory.path()).unwrap());
            let mut context = Context::new(Arc::clone(&engine)).unwrap();
            let mut exec = |mut command: Document| {
                command.insert("$db", "books");
                let reply = context.execute(&command, 1);
                assert_eq!(reply.get_f64("ok"), Ok(1.), "{command:?}: {reply:?}");
                reply
            };
            if step == 0 {
                let reply = exec(doc! {"insert":"pages","documents":[
                    {"_id":1,"title":"blue sky","body":"bright sky","tag":1},
                    {"_id":2,"title":"the","body":["sea","sea"],"tag":1},
                    {"_id":3,"tag":2},
                ]});
                assert_eq!(reply.get_i32("n"), Ok(3));
                let built = exec(doc! {"createIndexes":"pages","indexes":[
                    {"key":{"tag":1,"title":"text","body":"text"},"name":"words",
                     "weights":{"title":3},"language_override":"lang"}
                ]});
                assert_eq!(built.get_i32("numIndexesAfter"), Ok(2));
                continue;
            }
            if step == 1 {
                for (change, code) in [
                    (doc! {"lang": "unknown","title":"lost"}, 17262),
                    (doc! {"tag":[1],"body":"lost"}, 201),
                ] {
                    let error = exec(doc! {"update":"pages","updates":[
                        {"q":{"_id":1},"u":{"$set":change}}
                    ]});
                    assert_eq!(error.get_i32("n"), Ok(0));
                    assert_eq!(
                        error.get_array("writeErrors").unwrap()[0]
                            .as_document()
                            .unwrap()
                            .get_i32("code"),
                        Ok(code)
                    );
                }
            }
            let report = exec(doc! {"validate":"pages","full":true});
            assert_eq!(report.get_bool("valid"), Ok(true));
            assert_eq!(
                report
                    .get_document("keysPerIndex")
                    .unwrap()
                    .get_i32("words"),
                Ok(if step == 1 { 4 } else { 1 })
            );
            let reply =
                exec(doc! {"find":"pages","hint":"words","sort":{"_id":1},"projection":{"_id":1}});
            let rows = reply
                .get_document("cursor")
                .unwrap()
                .get_array("firstBatch")
                .unwrap();
            let ids: Vec<_> = rows
                .iter()
                .map(|row| row.as_document().unwrap().get_i32("_id").unwrap())
                .collect();
            assert_eq!(ids, if step == 1 { vec![1, 2] } else { vec![2] });
            if step == 1 {
                let reply = exec(doc! {"delete":"pages","deletes":[{"q":{"_id":1},"limit":1}]});
                assert_eq!(reply.get_i32("n"), Ok(1));
            }
        }
    });
}

#[test]
fn geographic_index_reopen_and_rollback() {
    on_worker(|| {
        let directory = tempfile::tempdir().unwrap();
        for step in 0..3 {
            let engine = Engine::new(Store::open(directory.path()).unwrap());
            let mut context = Context::new(Arc::clone(&engine)).unwrap();
            let mut exec = |mut command: Document| {
                command.insert("$db", "maps");
                let reply = context.execute(&command, 1);
                assert_eq!(reply.get_f64("ok"), Ok(1.), "{command:?}: {reply:?}");
                reply
            };
            if step == 0 {
                // MongoDB preserves a numeric option intended for the other
                // index family, including a non-reflexive NaN.
                let reply = exec(doc! {"createIndexes":"places","indexes":[
                    {"key":{"p":"2dsphere"},"name":"world","min":f64::NAN,"unique":true},
                    {"key":{"p":"2d"},"name":"plane","bits":20}
                ]});
                assert_eq!(reply.get_i32("numIndexesAfter"), Ok(3));
                let inserted = exec(doc! {"insert":"places","documents":[
                    {"_id":1,"p":[0,0]},{"_id":2,"p":[1,1]},{"_id":3}
                ]});
                assert_eq!(inserted.get_i32("n"), Ok(3));
                continue;
            }
            let listing = exec(doc! {"listIndexes":"places"});
            let indexes = listing
                .get_document("cursor")
                .unwrap()
                .get_array("firstBatch")
                .unwrap();
            assert_eq!(indexes.len(), 3);
            assert_eq!(
                indexes[1]
                    .as_document()
                    .unwrap()
                    .get_i32("2dsphereIndexVersion"),
                Ok(3)
            );
            assert_eq!(indexes[2].as_document().unwrap().get_i32("bits"), Ok(20));
            if step == 1 {
                for (pair, code) in [([0, 0], 11000), ([190, 20], 16755)] {
                    let error = exec(doc! {"update":"places","updates":[
                        {"q":{"_id":2},"u":{"$set":{"p":pair.to_vec()}}}
                    ]});
                    assert_eq!(error.get_i32("n"), Ok(0));
                    assert_eq!(
                        error.get_array("writeErrors").unwrap()[0]
                            .as_document()
                            .unwrap()
                            .get_i32("code"),
                        Ok(code)
                    );
                }
            }
            let report = exec(doc! {"validate":"places"});
            assert_eq!(report.get_bool("valid"), Ok(true));
            for hint in ["world", "plane"] {
                assert_eq!(
                    report.get_document("keysPerIndex").unwrap().get_i32(hint),
                    Ok(2)
                );
                let listing = exec(doc! {"find":"places","hint":hint,"filter":{
                    "p":{"$geoWithin":{"$centerSphere":[[0,0],0.04]}}
                },"sort":{"_id":1}});
                let rows = listing
                    .get_document("cursor")
                    .unwrap()
                    .get_array("firstBatch")
                    .unwrap();
                assert_eq!(rows.len(), if step == 1 { 2 } else { 1 });
                assert_eq!(rows[0].as_document().unwrap().get_i32("_id"), Ok(1));
            }
            // After rollback the nearest location to [1,1] is still the
            // second row. Reopening after its move must favor the origin.
            let nearest = if step == 1 { 2 } else { 1 };
            for command in [
                doc! {"find":"places","filter":{"p":{"$near":[1,1]}},"hint":"plane","limit":1},
                doc! {"aggregate":"places","pipeline":[
                    {"$geoNear":{"near":{"type":"Point","coordinates":[1,1]},"key":"p","distanceField":"d"}},
                    {"$limit":1}
                ],"hint":"world","cursor":{}},
            ] {
                let reply = exec(command);
                let rows = reply
                    .get_document("cursor")
                    .unwrap()
                    .get_array("firstBatch")
                    .unwrap();
                assert_eq!(rows.len(), 1);
                assert_eq!(rows[0].as_document().unwrap().get_i32("_id"), Ok(nearest));
            }
            if step == 1 {
                let reply = exec(doc! {"update":"places","updates":[
                    {"q":{"_id":2},"u":{"$set":{"p":[75,40]}}}
                ]});
                assert_eq!(reply.get_i32("nModified"), Ok(1));
            }
        }
    });
}

#[test]
fn session_listing_reference_in_memory() {
    on_worker(|| replay(Store::in_memory().unwrap(), SESSION_LISTING, 190));
}

#[test]
fn session_listing_reference_on_mako() {
    on_worker(|| {
        let directory = tempfile::tempdir().unwrap();
        replay(Store::open(directory.path()).unwrap(), SESSION_LISTING, 190);
    });
}

#[path = "aggregation_replay_queue.rs"]
mod replay_queue;

#[test]
#[ignore = "requires fixture paths supplied by scripts/test_mongodb.sh replay"]
fn captured_files_in_memory() {
    use std::sync::Mutex;
    use std::thread;
    let paths = std::env::var_os("MAKO_MONGODB_REPLAY_FILES").expect("missing capture paths");
    let traces: Vec<_> = std::env::split_paths(&paths).collect();
    let count = traces.len();
    let workers = std::env::var("MAKO_MONGODB_REPLAY_JOBS")
        .map(|s| s.parse::<usize>().expect("invalid replay job count"))
        .unwrap_or(4)
        .min(thread::available_parallelism().map_or(1, usize::from));
    let parts = replay_queue::schedule(traces, workers > 1);
    let workers = workers.min(parts.len());
    assert!(workers > 0, "expected at least one replay worker");
    println!(
        "Replaying {count} traces in {} groups on {workers} workers",
        parts.len()
    );
    let pending = Mutex::new(parts);
    let failed = Mutex::new(Vec::new());
    thread::scope(|scope| {
        for i in 0..workers {
            thread::Builder::new()
                .name(format!("replay-{i}"))
                .stack_size(8 * 1024 * 1024)
                .spawn_scoped(scope, || loop {
                    let Some(part) = pending.lock().unwrap().pop() else {
                        break;
                    };
                    let fixture = part.read();
                    let path = part.path;
                    let count = fixture.lines().count();
                    assert!(count > 0, "empty capture: {}", path.display());
                    println!("Replaying {count} cases from {}", path.display());
                    // A difference in one independent group must not
                    // prevent other traces from being checked.
                    // Caller-supplied traces must match exactly, even with a familiar name.
                    if let Some(diff) = replay_rows(
                        Store::in_memory().unwrap(),
                        &fixture,
                        count,
                        Default::default(),
                    ) {
                        eprintln!("{}: {diff}", path.display());
                        failed.lock().unwrap().push(path);
                    }
                })
                .unwrap();
        }
    });
    let failed = failed.into_inner().unwrap();
    assert!(
        failed.is_empty(),
        "{} groups failed: {failed:?}",
        failed.len()
    );
}

#[test]
fn apply_ops_uuid_and_unique_index_survive_reopen() {
    on_worker(|| {
        let dir = tempfile::tempdir().unwrap();
        let uuid = bson::Uuid::new();
        let create = doc! {"op":"c","ns":"restore.$cmd","ui":uuid,"o":{"create":"c"}};
        let first =
            doc! {"op":"i","ns":"restore.c","ui":uuid,"o":{"_id":1,"key":"unique","items":[1,2]}};
        for step in 0..3 {
            let engine = Engine::new(Store::open(dir.path()).unwrap());
            let mut ctx = Context::new(engine).unwrap();
            let mut execute = |mut c: Document| {
                c.insert("$db", "restore");
                ctx.execute(&c, 1)
            };
            assert_eq!(
                execute(doc! {"applyOps":[create.clone()]}).get_f64("ok"),
                Ok(1.0)
            );
            if step == 0 {
                assert_eq!(execute(doc!{"createIndexes":"c","indexes":[{"key":{"key":1},"unique":true,"name":"uq"}]}).get_f64("ok"),Ok(1.0));
                let duplicate =
                    doc! {"op":"i","ns":"restore.c","ui":uuid,"o":{"_id":2,"key":"unique"}};
                let result = execute(doc! {"applyOps":[first.clone(),duplicate]});
                assert_eq!(result.get_i32("code"), Ok(11000));
                assert_eq!(
                    result.get_array("results").unwrap(),
                    &vec![Bson::Boolean(true), Bson::Boolean(false)]
                );
                continue;
            }
            if step == 1 {
                let too_large = doc! {"op":"u","ns":"restore.c","ui":uuid,"o2":{"_id":1},
                "o":{"$v":2,"diff":{"u":{"key":"bad"},"sitems":{"a":true,"u4294967295":7}}}};
                assert_eq!(
                    execute(doc! {"applyOps":[too_large]}).get_i32("code"),
                    Ok(10334)
                );
                let wrong = doc! {"op":"d","ns":"restore.c","ui":bson::Uuid::new(),"o":{"_id":1}};
                assert_eq!(execute(doc! {"applyOps":[wrong]}).get_i32("code"), Ok(8));
            }
            let read = execute(doc! {"find":"c","hint":"uq","filter":{"key":"unique"}});
            let batch = read
                .get_document("cursor")
                .unwrap()
                .get_array("firstBatch")
                .unwrap();
            assert_eq!(batch, &vec![first.get("o").unwrap().clone()]);
            let details = execute(doc! {"validate":"c","full":true});
            assert_eq!(details.get_bool("valid"), Ok(true));
            if step == 2 {
                let delete = doc! {"op":"d","ns":"restore.c","ui":uuid,"o":{"_id":1}};
                assert_eq!(execute(doc! {"applyOps":[delete]}).get_f64("ok"), Ok(1.0));
                assert_eq!(execute(doc! {"count":"c"}).get_i32("n"), Ok(0));
            }
        }
    });
}

#[test]
fn lookup_restores_the_foreign_index_when_the_buffer_drains() {
    on_worker(|| {
        let mut context = Context::new(Engine::new(Store::in_memory().unwrap())).unwrap();
        let mut run = |mut command: Document| {
            command.insert("$db", "pinned");
            context.execute(&command, 1)
        };
        let docs: Vec<_> = (0..32).map(|id| doc! {"_id":id,"key":1}).collect();
        for command in [
            doc! {"insert":"rows","documents":[{"_id":1,"key":1}]},
            doc! {"insert":"foreign","documents":docs},
            doc! {"createIndexes":"foreign","indexes":[{"key":{"key":1},"name":"join_key"}]},
        ] {
            assert_eq!(run(command).get_f64("ok"), Ok(1.0));
        }
        let reply = run(doc! {"aggregate":"rows","pipeline":[
            {"$lookup":{"from":"foreign","localField":"key","foreignField":"key","as":"items"}},
            {"$unwind":"$items"}
        ], "cursor":{"batchSize":1}});
        let cursor = reply.get_document("cursor").unwrap();
        let id = cursor.get_i64("id").unwrap();
        assert_ne!(id, 0);
        assert_eq!(cursor.get_array("firstBatch").unwrap().len(), 1);
        assert_eq!(
            run(doc! {"dropIndexes":"foreign","index":"join_key"}).get_f64("ok"),
            Ok(1.0)
        );
        // $unwind holds one row of lookahead for the 32-row source batch.
        let more = doc! {"getMore":id,"collection":"rows","batchSize":30};
        let buffered = run(more.clone());
        assert_eq!(
            buffered
                .get_document("cursor")
                .unwrap()
                .get_array("nextBatch")
                .unwrap()
                .len(),
            30
        );
        let failed = run(more);
        assert_eq!(failed.get_i32("code"), Ok(175));
        assert_eq!(failed.get_str("errmsg"),Ok("Executor error during getMore :: caused by :: query plan killed :: index 'join_key' dropped"));
    });
}

#[test]
fn map_reduce_inline_counts_the_array_separately_from_the_reply() {
    on_worker(|| {
        let mut ctx = Context::new(Engine::new(Store::in_memory().unwrap())).unwrap();
        let inserted = ctx.execute(
            &doc! {"insert":"c","documents":[{"_id":1},{"_id":2}],"$db":"mr"},
            1,
        );
        assert_eq!(inserted.get_i32("n"), Ok(2));
        // 5 bytes for the array, then 33 bytes per result excluding string data.
        let limit = crate::expression::MAX_RESULT_BYTES;
        for (extra, expected) in [(0, limit - 1), (1, limit), (2, limit + 1)] {
            let cmd = doc! {
                "mapReduce":"c","map":"function(){emit(this._id,1)}",
                "reduce":"function(k,v){return Array.sum(v)}",
                "finalize":format!("function(k){{return 'a'.repeat(8396764+(k===2?{extra}:0))}}"),
                "out":{"inline":1},"$db":"mr"
            };
            let result = ctx.execute(&cmd, 1);
            if expected <= limit {
                assert_eq!(result.get_f64("ok"), Ok(1.0));
                assert_eq!(result.get_array("results").unwrap().len(), 2);
                assert_eq!(
                    crate::codec::reply_value_size(result.get("results").unwrap()).unwrap(),
                    expected
                );
            } else {
                assert_eq!(result.get_i32("code"), Ok(10334));
                assert!(result.get_str("errmsg").unwrap().starts_with(
                    "MapReduce internal error :: caused by :: BSONObj size: 16793601 (0x1004001)"
                ));
            }
        }
    });
}

#[test]
fn text_or_results_reference_in_memory() {
    on_worker(|| replay(Store::in_memory().unwrap(), TEXT_OR_RESULTS, 1584));
}

#[test]
fn text_or_results_reference_on_mako() {
    on_worker(|| {
        let directory = tempfile::tempdir().unwrap();
        replay(
            Store::open(directory.path()).unwrap(),
            TEXT_OR_RESULTS,
            1584,
        );
    });
}

#[test]
fn explain_timeseries_reference_in_memory() {
    on_worker(|| replay(Store::in_memory().unwrap(), EXPLAIN_TIMESERIES, 1566));
}

#[test]
fn explain_timeseries_reference_on_mako() {
    on_worker(|| {
        let directory = tempfile::tempdir().unwrap();
        replay(
            Store::open(directory.path()).unwrap(),
            EXPLAIN_TIMESERIES,
            1566,
        );
    });
}

#[test]
fn timeseries_output_reference_in_memory() {
    on_worker(|| replay(Store::in_memory().unwrap(), TIMESERIES_OUTPUT, 964));
}

#[test]
fn timeseries_output_reference_on_mako() {
    on_worker(|| {
        let directory = tempfile::tempdir().unwrap();
        replay(
            Store::open(directory.path()).unwrap(),
            TIMESERIES_OUTPUT,
            964,
        );
    });
}

#[test]
fn collection_counters_reference_in_memory() {
    on_worker(|| replay(Store::in_memory().unwrap(), COLLECTION_COUNTERS, 391));
}

#[test]
fn collection_counters_reference_on_mako() {
    on_worker(|| {
        let directory = tempfile::tempdir().unwrap();
        replay(
            Store::open(directory.path()).unwrap(),
            COLLECTION_COUNTERS,
            391,
        );
    });
}

#[test]
fn timeseries_stats_reference_in_memory() {
    on_worker(|| replay(Store::in_memory().unwrap(), TIMESERIES_STATS, 1972));
}

#[test]
fn timeseries_stats_reference_on_mako() {
    on_worker(|| {
        let directory = tempfile::tempdir().unwrap();
        replay(
            Store::open(directory.path()).unwrap(),
            TIMESERIES_STATS,
            1972,
        );
    });
}

#[test]
fn timeseries_counts_reference_in_memory() {
    on_worker(|| replay(Store::in_memory().unwrap(), TIMESERIES_COUNTS, 886));
}

#[test]
fn timeseries_counts_reference_on_mako() {
    on_worker(|| {
        let directory = tempfile::tempdir().unwrap();
        replay(
            Store::open(directory.path()).unwrap(),
            TIMESERIES_COUNTS,
            886,
        );
    });
}

#[test]
fn timeseries_geo_reads_reference_in_memory() {
    on_worker(|| replay(Store::in_memory().unwrap(), TIMESERIES_GEO_READS, 1855));
}

#[test]
fn timeseries_geo_reads_reference_on_mako() {
    on_worker(|| {
        let directory = tempfile::tempdir().unwrap();
        replay(
            Store::open(directory.path()).unwrap(),
            TIMESERIES_GEO_READS,
            1855,
        );
    });
}

#[test]
fn timeseries_geo_near_reference_in_memory() {
    on_worker(|| replay(Store::in_memory().unwrap(), TIMESERIES_GEO_NEAR, 916));
}

#[test]
fn timeseries_geo_near_reference_on_mako() {
    on_worker(|| {
        let directory = tempfile::tempdir().unwrap();
        replay(
            Store::open(directory.path()).unwrap(),
            TIMESERIES_GEO_NEAR,
            916,
        );
    });
}

#[test]
fn timeseries_geo_indexes_reference_in_memory() {
    on_worker(|| replay(Store::in_memory().unwrap(), TIMESERIES_GEO_INDEXES, 1156));
}

#[test]
fn timeseries_geo_indexes_reference_on_mako() {
    on_worker(|| {
        let directory = tempfile::tempdir().unwrap();
        replay(
            Store::open(directory.path()).unwrap(),
            TIMESERIES_GEO_INDEXES,
            1156,
        );
    });
}

#[test]
fn timeseries_bulk_reference_in_memory() {
    on_worker(|| replay(Store::in_memory().unwrap(), TIMESERIES_BULK, 572));
}

#[test]
fn timeseries_bulk_reference_on_mako() {
    on_worker(|| {
        let directory = tempfile::tempdir().unwrap();
        replay(Store::open(directory.path()).unwrap(), TIMESERIES_BULK, 572);
    });
}

#[test]
fn timeseries_deletes_reference_in_memory() {
    on_worker(|| replay(Store::in_memory().unwrap(), TIMESERIES_DELETES, 1829));
}

#[test]
fn timeseries_deletes_reference_on_mako() {
    on_worker(|| {
        let directory = tempfile::tempdir().unwrap();
        replay(
            Store::open(directory.path()).unwrap(),
            TIMESERIES_DELETES,
            1829,
        );
    });
}

#[test]
fn timeseries_updates_reference_in_memory() {
    on_worker(|| replay(Store::in_memory().unwrap(), TIMESERIES_UPDATES, 467));
}

#[test]
fn timeseries_updates_reference_on_mako() {
    on_worker(|| {
        let directory = tempfile::tempdir().unwrap();
        replay(
            Store::open(directory.path()).unwrap(),
            TIMESERIES_UPDATES,
            467,
        );
    });
}

#[test]
fn timeseries_partial_indexes_reference_in_memory() {
    on_worker(|| replay(Store::in_memory().unwrap(), TIMESERIES_PARTIAL_INDEXES, 757));
}

#[test]
fn timeseries_partial_indexes_reference_on_mako() {
    on_worker(|| {
        let directory = tempfile::tempdir().unwrap();
        replay(
            Store::open(directory.path()).unwrap(),
            TIMESERIES_PARTIAL_INDEXES,
            757,
        );
    });
}

#[test]
fn timeseries_index_changes_reference_in_memory() {
    on_worker(|| replay(Store::in_memory().unwrap(), TIMESERIES_INDEX_CHANGES, 744));
}

#[test]
fn timeseries_index_changes_reference_on_mako() {
    on_worker(|| {
        let directory = tempfile::tempdir().unwrap();
        replay(
            Store::open(directory.path()).unwrap(),
            TIMESERIES_INDEX_CHANGES,
            744,
        );
    });
}

#[test]
fn timeseries_indexes_reference_in_memory() {
    on_worker(|| replay(Store::in_memory().unwrap(), TIMESERIES_INDEXES, 1786));
}

#[test]
fn timeseries_indexes_reference_on_mako() {
    on_worker(|| {
        let directory = tempfile::tempdir().unwrap();
        replay(
            Store::open(directory.path()).unwrap(),
            TIMESERIES_INDEXES,
            1786,
        );
    });
}

#[test]
fn timeseries_reads_reference_in_memory() {
    on_worker(|| replay(Store::in_memory().unwrap(), TIMESERIES_READS, 607));
}

#[test]
fn timeseries_reads_reference_on_mako() {
    on_worker(|| {
        let directory = tempfile::tempdir().unwrap();
        replay(
            Store::open(directory.path()).unwrap(),
            TIMESERIES_READS,
            607,
        );
    });
}

#[test]
fn timeseries_measurements_reference_in_memory() {
    on_worker(|| replay(Store::in_memory().unwrap(), TIMESERIES_MEASUREMENTS, 700));
}

#[test]
fn timeseries_measurements_reference_on_mako() {
    on_worker(|| {
        let directory = tempfile::tempdir().unwrap();
        replay(
            Store::open(directory.path()).unwrap(),
            TIMESERIES_MEASUREMENTS,
            700,
        );
    });
}

#[test]
fn timeseries_unpack_reference_in_memory() {
    on_worker(|| replay(Store::in_memory().unwrap(), TIMESERIES_UNPACK, 172));
}

#[test]
fn timeseries_unpack_reference_on_mako() {
    on_worker(|| {
        let directory = tempfile::tempdir().unwrap();
        replay(
            Store::open(directory.path()).unwrap(),
            TIMESERIES_UNPACK,
            172,
        );
    });
}

#[test]
fn timeseries_diagnostics_reference_in_memory() {
    on_worker(|| replay(Store::in_memory().unwrap(), TIMESERIES_DIAGNOSTICS, 652));
}

#[test]
fn timeseries_diagnostics_reference_on_mako() {
    on_worker(|| {
        let directory = tempfile::tempdir().unwrap();
        replay(
            Store::open(directory.path()).unwrap(),
            TIMESERIES_DIAGNOSTICS,
            652,
        );
    });
}

#[test]
fn timeseries_changes_reference_in_memory() {
    on_worker(|| replay(Store::in_memory().unwrap(), TIMESERIES_CHANGES, 1123));
}

#[test]
fn timeseries_changes_reference_on_mako() {
    on_worker(|| {
        let directory = tempfile::tempdir().unwrap();
        replay(
            Store::open(directory.path()).unwrap(),
            TIMESERIES_CHANGES,
            1123,
        );
    });
}

#[test]
fn timeseries_catalog_reference_in_memory() {
    on_worker(|| replay(Store::in_memory().unwrap(), TIMESERIES_CATALOG, 1282));
}

#[test]
fn timeseries_catalog_reference_on_mako() {
    on_worker(|| {
        let directory = tempfile::tempdir().unwrap();
        replay(
            Store::open(directory.path()).unwrap(),
            TIMESERIES_CATALOG,
            1282,
        );
    });
}

#[test]
fn geo_index_results_reference_in_memory() {
    on_worker(|| replay(Store::in_memory().unwrap(), GEO_INDEX_RESULTS, 1817));
}

#[test]
fn geo_index_results_reference_on_mako() {
    on_worker(|| {
        let directory = tempfile::tempdir().unwrap();
        replay(
            Store::open(directory.path()).unwrap(),
            GEO_INDEX_RESULTS,
            1817,
        );
    });
}

#[test]
fn explain_geo_indexes_reference_in_memory() {
    on_worker(|| replay(Store::in_memory().unwrap(), EXPLAIN_GEO_INDEXES, 513));
}

#[test]
fn explain_geo_indexes_reference_on_mako() {
    on_worker(|| {
        let directory = tempfile::tempdir().unwrap();
        replay(
            Store::open(directory.path()).unwrap(),
            EXPLAIN_GEO_INDEXES,
            513,
        );
    });
}

#[test]
fn explain_search_commands_reference_in_memory() {
    on_worker(|| replay(Store::in_memory().unwrap(), EXPLAIN_SEARCH_COMMANDS, 1098));
}

#[test]
fn explain_search_commands_reference_on_mako() {
    on_worker(|| {
        let directory = tempfile::tempdir().unwrap();
        replay(
            Store::open(directory.path()).unwrap(),
            EXPLAIN_SEARCH_COMMANDS,
            1098,
        );
    });
}

#[test]
fn explain_proximity_reference_in_memory() {
    on_worker(|| replay(Store::in_memory().unwrap(), EXPLAIN_PROXIMITY, 1822));
}

#[test]
fn explain_proximity_reference_on_mako() {
    on_worker(|| {
        let directory = tempfile::tempdir().unwrap();
        replay(
            Store::open(directory.path()).unwrap(),
            EXPLAIN_PROXIMITY,
            1822,
        );
    });
}

#[test]
fn explain_text_or_reference_in_memory() {
    on_worker(|| replay(Store::in_memory().unwrap(), EXPLAIN_TEXT_OR, 3360));
}

#[test]
fn explain_text_or_reference_on_mako() {
    on_worker(|| {
        let directory = tempfile::tempdir().unwrap();
        replay(
            Store::open(directory.path()).unwrap(),
            EXPLAIN_TEXT_OR,
            3360,
        );
    });
}

#[test]
fn explain_aggregate_text_reference_in_memory() {
    on_worker(|| replay(Store::in_memory().unwrap(), EXPLAIN_AGGREGATE_TEXT, 2646));
}

#[test]
fn explain_aggregate_text_reference_on_mako() {
    on_worker(|| {
        let directory = tempfile::tempdir().unwrap();
        replay(
            Store::open(directory.path()).unwrap(),
            EXPLAIN_AGGREGATE_TEXT,
            2646,
        );
    });
}

#[test]
fn explain_cursor_batches_reference_in_memory() {
    on_worker(|| replay(Store::in_memory().unwrap(), EXPLAIN_CURSOR_BATCHES, 3000));
}

#[test]
fn explain_cursor_batches_reference_on_mako() {
    on_worker(|| {
        let directory = tempfile::tempdir().unwrap();
        replay(
            Store::open(directory.path()).unwrap(),
            EXPLAIN_CURSOR_BATCHES,
            3000,
        );
    });
}

#[test]
fn window_demand_reference_in_memory() {
    on_worker(|| replay(Store::in_memory().unwrap(), WINDOW_DEMAND, 1616));
}

#[test]
fn window_demand_reference_on_mako() {
    on_worker(|| {
        let directory = tempfile::tempdir().unwrap();
        replay(Store::open(directory.path()).unwrap(), WINDOW_DEMAND, 1616);
    });
}

#[test]
fn explain_fill_reference_in_memory() {
    on_worker(|| replay(Store::in_memory().unwrap(), EXPLAIN_FILL, 1812));
}

#[test]
fn explain_fill_reference_on_mako() {
    on_worker(|| {
        let directory = tempfile::tempdir().unwrap();
        replay(Store::open(directory.path()).unwrap(), EXPLAIN_FILL, 1812);
    });
}

#[test]
fn explain_windows_reference_in_memory() {
    on_worker(|| replay(Store::in_memory().unwrap(), EXPLAIN_WINDOWS, 4176));
}

#[test]
fn explain_windows_reference_on_mako() {
    on_worker(|| {
        let directory = tempfile::tempdir().unwrap();
        replay(
            Store::open(directory.path()).unwrap(),
            EXPLAIN_WINDOWS,
            4176,
        );
    });
}

#[test]
fn explain_index_predicates_reference_in_memory() {
    on_worker(|| replay(Store::in_memory().unwrap(), EXPLAIN_INDEX_PREDICATES, 1600));
}

#[test]
fn explain_index_predicates_reference_on_mako() {
    on_worker(|| {
        let directory = tempfile::tempdir().unwrap();
        replay(
            Store::open(directory.path()).unwrap(),
            EXPLAIN_INDEX_PREDICATES,
            1600,
        );
    });
}

#[test]
fn explain_densify_reference_in_memory() {
    on_worker(|| replay(Store::in_memory().unwrap(), EXPLAIN_DENSIFY, 2304));
}

#[test]
fn explain_densify_reference_on_mako() {
    on_worker(|| {
        let directory = tempfile::tempdir().unwrap();
        replay(
            Store::open(directory.path()).unwrap(),
            EXPLAIN_DENSIFY,
            2304,
        );
    });
}

#[test]
fn explain_redact_filters_reference_in_memory() {
    on_worker(|| replay(Store::in_memory().unwrap(), EXPLAIN_REDACT_FILTERS, 1284));
}

#[test]
fn explain_redact_filters_reference_on_mako() {
    on_worker(|| {
        let directory = tempfile::tempdir().unwrap();
        replay(
            Store::open(directory.path()).unwrap(),
            EXPLAIN_REDACT_FILTERS,
            1284,
        );
    });
}

#[test]
fn explain_bucket_stages_reference_in_memory() {
    on_worker(|| replay(Store::in_memory().unwrap(), EXPLAIN_BUCKET_STAGES, 3072));
}

#[test]
fn explain_bucket_stages_reference_on_mako() {
    on_worker(|| {
        let directory = tempfile::tempdir().unwrap();
        replay(
            Store::open(directory.path()).unwrap(),
            EXPLAIN_BUCKET_STAGES,
            3072,
        );
    });
}

#[test]
fn lookup_join_results_reference_in_memory() {
    on_worker(|| replay(Store::in_memory().unwrap(), LOOKUP_JOIN_RESULTS, 648));
}

#[test]
fn lookup_join_results_reference_on_mako() {
    on_worker(|| {
        let directory = tempfile::tempdir().unwrap();
        replay(
            Store::open(directory.path()).unwrap(),
            LOOKUP_JOIN_RESULTS,
            648,
        );
    });
}

#[test]
fn explain_native_lookup_reference_in_memory() {
    on_worker(|| replay(Store::in_memory().unwrap(), EXPLAIN_NATIVE_LOOKUP, 3168));
}

#[test]
fn explain_native_lookup_reference_on_mako() {
    on_worker(|| {
        let directory = tempfile::tempdir().unwrap();
        replay(
            Store::open(directory.path()).unwrap(),
            EXPLAIN_NATIVE_LOOKUP,
            3168,
        );
    });
}

#[test]
fn explain_expression_indexes_reference_in_memory() {
    on_worker(|| {
        replay(
            Store::in_memory().unwrap(),
            EXPLAIN_EXPRESSION_INDEXES,
            2016,
        )
    });
}

#[test]
fn explain_expression_indexes_reference_on_mako() {
    on_worker(|| {
        let directory = tempfile::tempdir().unwrap();
        replay(
            Store::open(directory.path()).unwrap(),
            EXPLAIN_EXPRESSION_INDEXES,
            2016,
        );
    });
}

#[test]
fn explain_lookup_reference_in_memory() {
    on_worker(|| replay(Store::in_memory().unwrap(), EXPLAIN_LOOKUP, 4404));
}

#[test]
fn explain_lookup_reference_on_mako() {
    on_worker(|| {
        let directory = tempfile::tempdir().unwrap();
        replay(Store::open(directory.path()).unwrap(), EXPLAIN_LOOKUP, 4404);
    });
}

#[test]
fn join_pages_reference_in_memory() {
    on_worker(|| replay(Store::in_memory().unwrap(), JOIN_PAGES, 268));
}

#[test]
fn join_pages_reference_on_mako() {
    on_worker(|| {
        let directory = tempfile::tempdir().unwrap();
        replay(Store::open(directory.path()).unwrap(), JOIN_PAGES, 268);
    });
}

#[test]
fn explain_union_reference_in_memory() {
    on_worker(|| replay(Store::in_memory().unwrap(), EXPLAIN_UNION, 2184));
}

#[test]
fn explain_union_reference_on_mako() {
    on_worker(|| {
        let directory = tempfile::tempdir().unwrap();
        replay(Store::open(directory.path()).unwrap(), EXPLAIN_UNION, 2184);
    });
}

#[test]
fn explain_graph_lookup_reference_in_memory() {
    on_worker(|| replay(Store::in_memory().unwrap(), EXPLAIN_GRAPH_LOOKUP, 1992));
}

#[test]
fn explain_graph_lookup_reference_on_mako() {
    on_worker(|| {
        let directory = tempfile::tempdir().unwrap();
        replay(
            Store::open(directory.path()).unwrap(),
            EXPLAIN_GRAPH_LOOKUP,
            1992,
        );
    });
}

#[test]
fn explain_facets_reference_in_memory() {
    on_worker(|| replay(Store::in_memory().unwrap(), EXPLAIN_FACETS, 2502));
}

#[test]
fn explain_facets_reference_on_mako() {
    on_worker(|| {
        let directory = tempfile::tempdir().unwrap();
        replay(Store::open(directory.path()).unwrap(), EXPLAIN_FACETS, 2502);
    });
}

#[test]
fn explain_count_collations_reference_in_memory() {
    on_worker(|| replay(Store::in_memory().unwrap(), EXPLAIN_COUNT_COLLATIONS, 1792));
}

#[test]
fn explain_count_collations_reference_on_mako() {
    on_worker(|| {
        let directory = tempfile::tempdir().unwrap();
        replay(
            Store::open(directory.path()).unwrap(),
            EXPLAIN_COUNT_COLLATIONS,
            1792,
        );
    });
}

#[test]
fn explain_find_sorts_reference_in_memory() {
    on_worker(|| replay(Store::in_memory().unwrap(), EXPLAIN_FIND_SORTS, 2520));
}

#[test]
fn explain_find_sorts_reference_on_mako() {
    on_worker(|| {
        let directory = tempfile::tempdir().unwrap();
        replay(
            Store::open(directory.path()).unwrap(),
            EXPLAIN_FIND_SORTS,
            2520,
        );
    });
}

#[test]
fn explain_find_trials_reference_in_memory() {
    on_worker(|| replay(Store::in_memory().unwrap(), EXPLAIN_FIND_TRIALS, 3200));
}

#[test]
fn explain_find_trials_reference_on_mako() {
    on_worker(|| {
        let directory = tempfile::tempdir().unwrap();
        replay(
            Store::open(directory.path()).unwrap(),
            EXPLAIN_FIND_TRIALS,
            3200,
        );
    });
}

#[test]
fn explain_find_natural_reference_in_memory() {
    on_worker(|| replay(Store::in_memory().unwrap(), EXPLAIN_FIND_NATURAL, 1872));
}

#[test]
fn explain_find_natural_reference_on_mako() {
    on_worker(|| {
        let directory = tempfile::tempdir().unwrap();
        replay(
            Store::open(directory.path()).unwrap(),
            EXPLAIN_FIND_NATURAL,
            1872,
        );
    });
}

#[test]
fn explain_find_scans_reference_in_memory() {
    on_worker(|| replay(Store::in_memory().unwrap(), EXPLAIN_FIND_SCANS, 4032));
}

#[test]
fn explain_find_scans_reference_on_mako() {
    on_worker(|| {
        let directory = tempfile::tempdir().unwrap();
        replay(
            Store::open(directory.path()).unwrap(),
            EXPLAIN_FIND_SCANS,
            4032,
        );
    });
}

#[test]
fn explain_collation_bounds_reference_in_memory() {
    on_worker(|| replay(Store::in_memory().unwrap(), EXPLAIN_COLLATION_BOUNDS, 1872));
}

#[test]
fn explain_collation_bounds_reference_on_mako() {
    on_worker(|| {
        let directory = tempfile::tempdir().unwrap();
        replay(
            Store::open(directory.path()).unwrap(),
            EXPLAIN_COLLATION_BOUNDS,
            1872,
        );
    });
}

#[test]
fn explain_clustered_trials_reference_in_memory() {
    on_worker(|| replay(Store::in_memory().unwrap(), EXPLAIN_CLUSTERED_TRIALS, 2592));
}

#[test]
fn explain_clustered_trials_reference_on_mako() {
    on_worker(|| {
        let directory = tempfile::tempdir().unwrap();
        replay(
            Store::open(directory.path()).unwrap(),
            EXPLAIN_CLUSTERED_TRIALS,
            2592,
        );
    });
}

#[test]
fn explain_point_projections_reference_in_memory() {
    on_worker(|| replay(Store::in_memory().unwrap(), EXPLAIN_POINT_PROJECTIONS, 2592));
}

#[test]
fn explain_point_projections_reference_on_mako() {
    on_worker(|| {
        let directory = tempfile::tempdir().unwrap();
        replay(
            Store::open(directory.path()).unwrap(),
            EXPLAIN_POINT_PROJECTIONS,
            2592,
        );
    });
}

#[test]
fn explain_map_reduce_reference_in_memory() {
    on_worker(|| replay(Store::in_memory().unwrap(), EXPLAIN_MAP_REDUCE, 2256));
}

#[test]
fn explain_map_reduce_reference_on_mako() {
    on_worker(|| {
        let directory = tempfile::tempdir().unwrap();
        replay(
            Store::open(directory.path()).unwrap(),
            EXPLAIN_MAP_REDUCE,
            2256,
        );
    });
}

#[test]
fn explain_group_trials_reference_in_memory() {
    on_worker(|| replay(Store::in_memory().unwrap(), EXPLAIN_GROUP_TRIALS, 2520));
}

#[test]
fn explain_group_trials_reference_on_mako() {
    on_worker(|| {
        let directory = tempfile::tempdir().unwrap();
        replay(
            Store::open(directory.path()).unwrap(),
            EXPLAIN_GROUP_TRIALS,
            2520,
        );
    });
}

#[test]
fn distinct_path_expression_reference_in_memory() {
    on_worker(|| replay(Store::in_memory().unwrap(), DISTINCT_PATH_EXPRESSION, 297));
}

#[test]
fn distinct_path_expression_reference_on_mako() {
    on_worker(|| {
        let directory = tempfile::tempdir().unwrap();
        replay(
            Store::open(directory.path()).unwrap(),
            DISTINCT_PATH_EXPRESSION,
            297,
        );
    });
}

#[test]
fn explain_view_reads_reference_in_memory() {
    on_worker(|| replay(Store::in_memory().unwrap(), EXPLAIN_VIEW_READS, 3388));
}

#[test]
fn explain_view_reads_reference_on_mako() {
    on_worker(|| {
        let directory = tempfile::tempdir().unwrap();
        replay(
            Store::open(directory.path()).unwrap(),
            EXPLAIN_VIEW_READS,
            3388,
        );
    });
}

#[test]
fn group_distinct_reference_in_memory() {
    on_worker(|| replay(Store::in_memory().unwrap(), GROUP_DISTINCT, 2647));
}

#[test]
fn group_distinct_reference_on_mako() {
    on_worker(|| {
        let directory = tempfile::tempdir().unwrap();
        replay(Store::open(directory.path()).unwrap(), GROUP_DISTINCT, 2647);
    });
}

#[test]
fn explain_group_distinct_reference_in_memory() {
    on_worker(|| replay(Store::in_memory().unwrap(), EXPLAIN_GROUP_DISTINCT, 2822));
}

#[test]
fn explain_group_distinct_reference_on_mako() {
    on_worker(|| {
        let directory = tempfile::tempdir().unwrap();
        replay(
            Store::open(directory.path()).unwrap(),
            EXPLAIN_GROUP_DISTINCT,
            2822,
        );
    });
}

#[test]
fn explain_groups_reference_in_memory() {
    on_worker(|| replay(Store::in_memory().unwrap(), EXPLAIN_GROUPS, 3144));
}

#[test]
fn explain_groups_reference_on_mako() {
    on_worker(|| {
        let directory = tempfile::tempdir().unwrap();
        replay(Store::open(directory.path()).unwrap(), EXPLAIN_GROUPS, 3144);
    });
}

#[test]
fn explain_group_stages_reference_in_memory() {
    on_worker(|| replay(Store::in_memory().unwrap(), EXPLAIN_GROUP_STAGES, 2684));
}

#[test]
fn explain_group_stages_reference_on_mako() {
    on_worker(|| {
        let directory = tempfile::tempdir().unwrap();
        replay(
            Store::open(directory.path()).unwrap(),
            EXPLAIN_GROUP_STAGES,
            2684,
        );
    });
}

#[test]
fn explain_point_collations_reference_in_memory() {
    on_worker(|| replay(Store::in_memory().unwrap(), EXPLAIN_POINT_COLLATIONS, 1008));
}

#[test]
fn explain_point_collations_reference_on_mako() {
    on_worker(|| {
        let directory = tempfile::tempdir().unwrap();
        replay(
            Store::open(directory.path()).unwrap(),
            EXPLAIN_POINT_COLLATIONS,
            1008,
        );
    });
}

#[test]
fn explain_aggregate_pairs_reference_in_memory() {
    on_worker(|| replay(Store::in_memory().unwrap(), EXPLAIN_AGGREGATE_PAIRS, 3600));
}

#[test]
fn explain_aggregate_pairs_reference_on_mako() {
    on_worker(|| {
        let directory = tempfile::tempdir().unwrap();
        replay(
            Store::open(directory.path()).unwrap(),
            EXPLAIN_AGGREGATE_PAIRS,
            3600,
        );
    });
}

#[test]
fn explain_views_reference_in_memory() {
    on_worker(|| replay(Store::in_memory().unwrap(), EXPLAIN_VIEWS, 2179));
}

#[test]
fn explain_views_reference_on_mako() {
    on_worker(|| {
        let directory = tempfile::tempdir().unwrap();
        replay(Store::open(directory.path()).unwrap(), EXPLAIN_VIEWS, 2179);
    });
}

#[test]
fn explain_sources_reference_in_memory() {
    on_worker(|| replay(Store::in_memory().unwrap(), EXPLAIN_SOURCES, 896));
}

#[test]
fn explain_sources_reference_on_mako() {
    on_worker(|| {
        let directory = tempfile::tempdir().unwrap();
        replay(Store::open(directory.path()).unwrap(), EXPLAIN_SOURCES, 896);
    });
}

#[test]
fn explain_documents_reference_in_memory() {
    on_worker(|| replay(Store::in_memory().unwrap(), EXPLAIN_DOCUMENTS, 588));
}

#[test]
fn explain_documents_reference_on_mako() {
    on_worker(|| {
        let directory = tempfile::tempdir().unwrap();
        replay(
            Store::open(directory.path()).unwrap(),
            EXPLAIN_DOCUMENTS,
            588,
        );
    });
}

#[test]
fn explain_aggregate_options_reference_in_memory() {
    on_worker(|| replay(Store::in_memory().unwrap(), EXPLAIN_AGGREGATE_OPTIONS, 1484));
}

#[test]
fn explain_aggregate_options_reference_on_mako() {
    on_worker(|| {
        let directory = tempfile::tempdir().unwrap();
        replay(
            Store::open(directory.path()).unwrap(),
            EXPLAIN_AGGREGATE_OPTIONS,
            1484,
        );
    });
}

#[test]
fn explain_aggregate_stages_reference_in_memory() {
    on_worker(|| replay(Store::in_memory().unwrap(), EXPLAIN_AGGREGATE_STAGES, 1147));
}

#[test]
fn explain_aggregate_stages_reference_on_mako() {
    on_worker(|| {
        let directory = tempfile::tempdir().unwrap();
        replay(
            Store::open(directory.path()).unwrap(),
            EXPLAIN_AGGREGATE_STAGES,
            1147,
        );
    });
}

#[test]
fn explain_aggregate_sorts_reference_in_memory() {
    on_worker(|| replay(Store::in_memory().unwrap(), EXPLAIN_AGGREGATE_SORTS, 2520));
}

#[test]
fn explain_aggregate_sorts_reference_on_mako() {
    on_worker(|| {
        let directory = tempfile::tempdir().unwrap();
        replay(
            Store::open(directory.path()).unwrap(),
            EXPLAIN_AGGREGATE_SORTS,
            2520,
        );
    });
}

#[test]
fn explain_aggregate_reference_in_memory() {
    on_worker(|| replay(Store::in_memory().unwrap(), EXPLAIN_AGGREGATE, 2988));
}

#[test]
fn explain_aggregate_reference_on_mako() {
    on_worker(|| {
        let directory = tempfile::tempdir().unwrap();
        replay(
            Store::open(directory.path()).unwrap(),
            EXPLAIN_AGGREGATE,
            2988,
        );
    });
}

#[test]
fn explain_write_options_reference_in_memory() {
    on_worker(|| replay(Store::in_memory().unwrap(), EXPLAIN_WRITE_OPTIONS, 2028));
}

#[test]
fn explain_write_options_reference_on_mako() {
    on_worker(|| {
        let directory = tempfile::tempdir().unwrap();
        replay(
            Store::open(directory.path()).unwrap(),
            EXPLAIN_WRITE_OPTIONS,
            2028,
        );
    });
}

#[test]
fn write_selection_reference_in_memory() {
    on_worker(|| replay(Store::in_memory().unwrap(), WRITE_SELECTION, 1302));
}

#[test]
fn write_selection_reference_on_mako() {
    on_worker(|| {
        let directory = tempfile::tempdir().unwrap();
        replay(
            Store::open(directory.path()).unwrap(),
            WRITE_SELECTION,
            1302,
        );
    });
}

#[test]
fn explain_write_sorts_reference_in_memory() {
    on_worker(|| replay(Store::in_memory().unwrap(), EXPLAIN_WRITE_SORTS, 2484));
}

#[test]
fn explain_write_sorts_reference_on_mako() {
    on_worker(|| {
        let directory = tempfile::tempdir().unwrap();
        replay(
            Store::open(directory.path()).unwrap(),
            EXPLAIN_WRITE_SORTS,
            2484,
        );
    });
}

#[test]
fn explain_writes_reference_in_memory() {
    on_worker(|| replay(Store::in_memory().unwrap(), EXPLAIN_WRITES, 1998));
}

#[test]
fn explain_writes_reference_on_mako() {
    on_worker(|| {
        let directory = tempfile::tempdir().unwrap();
        replay(Store::open(directory.path()).unwrap(), EXPLAIN_WRITES, 1998);
    });
}

#[test]
fn explain_trials_reference_in_memory() {
    on_worker(|| replay(Store::in_memory().unwrap(), EXPLAIN_TRIALS, 1320));
}

#[test]
fn explain_trials_reference_on_mako() {
    on_worker(|| {
        let directory = tempfile::tempdir().unwrap();
        replay(Store::open(directory.path()).unwrap(), EXPLAIN_TRIALS, 1320);
    });
}

#[test]
fn explain_distinct_reference_in_memory() {
    on_worker(|| replay(Store::in_memory().unwrap(), EXPLAIN_DISTINCT, 2230));
}

#[test]
fn explain_distinct_reference_on_mako() {
    on_worker(|| {
        let directory = tempfile::tempdir().unwrap();
        replay(
            Store::open(directory.path()).unwrap(),
            EXPLAIN_DISTINCT,
            2230,
        );
    });
}

#[test]
fn explain_count_reference_in_memory() {
    on_worker(|| replay(Store::in_memory().unwrap(), EXPLAIN_COUNT, 2196));
}

#[test]
fn explain_count_reference_on_mako() {
    on_worker(|| {
        let directory = tempfile::tempdir().unwrap();
        replay(Store::open(directory.path()).unwrap(), EXPLAIN_COUNT, 2196);
    });
}

#[test]
fn clustered_metrics_reference_in_memory() {
    on_worker(|| replay(Store::in_memory().unwrap(), CLUSTERED_METRICS, 1304));
}

#[test]
fn clustered_metrics_reference_on_mako() {
    on_worker(|| {
        let directory = tempfile::tempdir().unwrap();
        replay(
            Store::open(directory.path()).unwrap(),
            CLUSTERED_METRICS,
            1304,
        );
    });
}

#[test]
fn clustered_bounds_reference_in_memory() {
    on_worker(|| replay(Store::in_memory().unwrap(), CLUSTERED_BOUNDS, 1560));
}

#[test]
fn clustered_bounds_reference_on_mako() {
    on_worker(|| {
        let directory = tempfile::tempdir().unwrap();
        replay(
            Store::open(directory.path()).unwrap(),
            CLUSTERED_BOUNDS,
            1560,
        );
    });
}

#[test]
fn clustered_explain_reference_in_memory() {
    on_worker(|| replay(Store::in_memory().unwrap(), CLUSTERED_EXPLAIN, 1520));
}

#[test]
fn clustered_explain_reference_on_mako() {
    on_worker(|| {
        let directory = tempfile::tempdir().unwrap();
        replay(
            Store::open(directory.path()).unwrap(),
            CLUSTERED_EXPLAIN,
            1520,
        );
    });
}

#[test]
fn clustered_tailable_reference_in_memory() {
    on_worker(|| replay(Store::in_memory().unwrap(), CLUSTERED_TAILABLE, 216));
}

#[test]
fn clustered_tailable_reference_on_mako() {
    on_worker(|| {
        let directory = tempfile::tempdir().unwrap();
        replay(
            Store::open(directory.path()).unwrap(),
            CLUSTERED_TAILABLE,
            216,
        );
    });
}

#[test]
fn clustered_writes_reference_in_memory() {
    on_worker(|| replay(Store::in_memory().unwrap(), CLUSTERED_WRITES, 2596));
}

#[test]
fn clustered_writes_reference_on_mako() {
    on_worker(|| {
        let directory = tempfile::tempdir().unwrap();
        replay(
            Store::open(directory.path()).unwrap(),
            CLUSTERED_WRITES,
            2596,
        );
    });
}

#[test]
fn clustered_conversion_reference_in_memory() {
    on_worker(|| replay(Store::in_memory().unwrap(), CLUSTERED_CONVERSION, 328));
}

#[test]
fn clustered_conversion_reference_on_mako() {
    on_worker(|| {
        let directory = tempfile::tempdir().unwrap();
        replay(
            Store::open(directory.path()).unwrap(),
            CLUSTERED_CONVERSION,
            328,
        );
    });
}

#[test]
fn clustered_record_ids_reference_in_memory() {
    on_worker(|| replay(Store::in_memory().unwrap(), CLUSTERED_RECORD_IDS, 834));
}

#[test]
fn clustered_record_ids_reference_on_mako() {
    on_worker(|| {
        let directory = tempfile::tempdir().unwrap();
        replay(
            Store::open(directory.path()).unwrap(),
            CLUSTERED_RECORD_IDS,
            834,
        );
    });
}

#[test]
fn clustered_reads_reference_in_memory() {
    on_worker(|| replay(Store::in_memory().unwrap(), CLUSTERED_READS, 1404));
}

#[test]
fn clustered_reads_reference_on_mako() {
    on_worker(|| {
        let directory = tempfile::tempdir().unwrap();
        replay(
            Store::open(directory.path()).unwrap(),
            CLUSTERED_READS,
            1404,
        );
    });
}

#[test]
fn storage_catalog_reference_in_memory() {
    on_worker(|| replay(Store::in_memory().unwrap(), STORAGE_CATALOG, 324));
}

#[test]
fn storage_catalog_reference_on_mako() {
    on_worker(|| {
        let directory = tempfile::tempdir().unwrap();
        replay(Store::open(directory.path()).unwrap(), STORAGE_CATALOG, 324);
    });
}

#[test]
fn clustered_indexes_reference_in_memory() {
    on_worker(|| replay(Store::in_memory().unwrap(), CLUSTERED_INDEXES, 1049));
}

#[test]
fn clustered_indexes_reference_on_mako() {
    on_worker(|| {
        let directory = tempfile::tempdir().unwrap();
        replay(
            Store::open(directory.path()).unwrap(),
            CLUSTERED_INDEXES,
            1049,
        );
    });
}

#[test]
fn clustered_collections_reference_in_memory() {
    on_worker(|| replay(Store::in_memory().unwrap(), CLUSTERED_COLLECTIONS, 565));
}

#[test]
fn clustered_collections_reference_on_mako() {
    on_worker(|| {
        let directory = tempfile::tempdir().unwrap();
        replay(
            Store::open(directory.path()).unwrap(),
            CLUSTERED_COLLECTIONS,
            565,
        );
    });
}

#[test]
fn collation_plan_cache_reference_in_memory() {
    on_worker(|| replay(Store::in_memory().unwrap(), COLLATION_PLAN_CACHE, 1173));
}

#[test]
fn collation_plan_cache_reference_on_mako() {
    on_worker(|| {
        let directory = tempfile::tempdir().unwrap();
        replay(
            Store::open(directory.path()).unwrap(),
            COLLATION_PLAN_CACHE,
            1173,
        );
    });
}

#[test]
fn collation_outputs_reference_in_memory() {
    on_worker(|| replay(Store::in_memory().unwrap(), COLLATION_OUTPUTS, 906));
}

#[test]
fn collation_outputs_reference_on_mako() {
    on_worker(|| {
        let directory = tempfile::tempdir().unwrap();
        replay(
            Store::open(directory.path()).unwrap(),
            COLLATION_OUTPUTS,
            906,
        );
    });
}

#[test]
fn collation_map_reduce_reference_in_memory() {
    on_worker(|| replay(Store::in_memory().unwrap(), COLLATION_MAP_REDUCE, 516));
}

#[test]
fn collation_map_reduce_reference_on_mako() {
    on_worker(|| {
        let directory = tempfile::tempdir().unwrap();
        replay(
            Store::open(directory.path()).unwrap(),
            COLLATION_MAP_REDUCE,
            516,
        );
    });
}

#[test]
fn membership_hints_reference_in_memory() {
    on_worker(|| replay(Store::in_memory().unwrap(), MEMBERSHIP_HINTS, 2588));
}

#[test]
fn membership_hints_reference_on_mako() {
    on_worker(|| {
        let directory = tempfile::tempdir().unwrap();
        replay(
            Store::open(directory.path()).unwrap(),
            MEMBERSHIP_HINTS,
            2588,
        );
    });
}

#[test]
fn collation_joins_reference_in_memory() {
    on_worker(|| replay(Store::in_memory().unwrap(), COLLATION_JOINS, 1512));
}

#[test]
fn collation_joins_reference_on_mako() {
    on_worker(|| {
        let directory = tempfile::tempdir().unwrap();
        replay(
            Store::open(directory.path()).unwrap(),
            COLLATION_JOINS,
            1512,
        );
    });
}

#[test]
fn collation_view_reads_reference_in_memory() {
    on_worker(|| replay(Store::in_memory().unwrap(), COLLATION_VIEW_READS, 3780));
}

#[test]
fn collation_view_reads_reference_on_mako() {
    on_worker(|| {
        let directory = tempfile::tempdir().unwrap();
        replay(
            Store::open(directory.path()).unwrap(),
            COLLATION_VIEW_READS,
            3780,
        );
    });
}

#[test]
fn collation_views_reference_in_memory() {
    on_worker(|| replay(Store::in_memory().unwrap(), COLLATION_VIEWS, 296));
}

#[test]
fn collation_views_reference_on_mako() {
    on_worker(|| {
        let directory = tempfile::tempdir().unwrap();
        replay(Store::open(directory.path()).unwrap(), COLLATION_VIEWS, 296);
    });
}

#[test]
fn identifier_options_reference_in_memory() {
    on_worker(|| replay(Store::in_memory().unwrap(), IDENTIFIER_OPTIONS, 767));
}

#[test]
fn identifier_options_reference_on_mako() {
    on_worker(|| {
        let directory = tempfile::tempdir().unwrap();
        replay(
            Store::open(directory.path()).unwrap(),
            IDENTIFIER_OPTIONS,
            767,
        );
    });
}

#[test]
fn insert_reservations_reference_in_memory() {
    on_worker(|| replay(Store::in_memory().unwrap(), INSERT_RESERVATIONS, 764));
}

#[test]
fn insert_reservations_reference_on_mako() {
    on_worker(|| {
        let directory = tempfile::tempdir().unwrap();
        replay(
            Store::open(directory.path()).unwrap(),
            INSERT_RESERVATIONS,
            764,
        );
    });
}

#[test]
fn collation_identifiers_reference_in_memory() {
    on_worker(|| replay(Store::in_memory().unwrap(), COLLATION_IDENTIFIERS, 700));
}

#[test]
fn collation_identifiers_reference_on_mako() {
    on_worker(|| {
        let directory = tempfile::tempdir().unwrap();
        replay(
            Store::open(directory.path()).unwrap(),
            COLLATION_IDENTIFIERS,
            700,
        );
    });
}

#[test]
fn collation_defaults_reference_in_memory() {
    on_worker(|| replay(Store::in_memory().unwrap(), COLLATION_DEFAULTS, 2680));
}

#[test]
fn collation_defaults_reference_on_mako() {
    on_worker(|| {
        let directory = tempfile::tempdir().unwrap();
        replay(
            Store::open(directory.path()).unwrap(),
            COLLATION_DEFAULTS,
            2680,
        );
    });
}

#[test]
fn collation_collections_reference_in_memory() {
    on_worker(|| replay(Store::in_memory().unwrap(), COLLATION_COLLECTIONS, 736));
}

#[test]
fn collation_collections_reference_on_mako() {
    on_worker(|| {
        let directory = tempfile::tempdir().unwrap();
        replay(
            Store::open(directory.path()).unwrap(),
            COLLATION_COLLECTIONS,
            736,
        );
    });
}

#[test]
fn collation_index_keys_reference_in_memory() {
    on_worker(|| replay(Store::in_memory().unwrap(), COLLATION_INDEX_KEYS, 216));
}

#[test]
fn collation_index_keys_reference_on_mako() {
    on_worker(|| {
        let directory = tempfile::tempdir().unwrap();
        replay(
            Store::open(directory.path()).unwrap(),
            COLLATION_INDEX_KEYS,
            216,
        );
    });
}

#[test]
fn collation_index_reads_reference_in_memory() {
    on_worker(|| replay(Store::in_memory().unwrap(), COLLATION_INDEX_READS, 1304));
}

#[test]
fn collation_index_reads_reference_on_mako() {
    on_worker(|| {
        let directory = tempfile::tempdir().unwrap();
        replay(
            Store::open(directory.path()).unwrap(),
            COLLATION_INDEX_READS,
            1304,
        );
    });
}

#[test]
fn collation_indexes_reference_in_memory() {
    on_worker(|| replay(Store::in_memory().unwrap(), COLLATION_INDEXES, 582));
}

#[test]
fn collation_indexes_reference_on_mako() {
    on_worker(|| {
        let directory = tempfile::tempdir().unwrap();
        replay(
            Store::open(directory.path()).unwrap(),
            COLLATION_INDEXES,
            582,
        );
    });
}

#[test]
fn collation_writes_reference_in_memory() {
    on_worker(|| replay(Store::in_memory().unwrap(), COLLATION_WRITES, 1392));
}

#[test]
fn collation_writes_reference_on_mako() {
    on_worker(|| {
        let directory = tempfile::tempdir().unwrap();
        replay(
            Store::open(directory.path()).unwrap(),
            COLLATION_WRITES,
            1392,
        );
    });
}

#[test]
fn collation_raw_reference_in_memory() {
    on_worker(|| replay(Store::in_memory().unwrap(), COLLATION_RAW, 126));
}

#[test]
fn collation_raw_reference_on_mako() {
    on_worker(|| {
        let directory = tempfile::tempdir().unwrap();
        replay(Store::open(directory.path()).unwrap(), COLLATION_RAW, 126);
    });
}

#[test]
fn collation_commands_reference_in_memory() {
    on_worker(|| replay(Store::in_memory().unwrap(), COLLATION_COMMANDS, 964));
}

#[test]
fn collation_commands_reference_on_mako() {
    on_worker(|| {
        let directory = tempfile::tempdir().unwrap();
        replay(
            Store::open(directory.path()).unwrap(),
            COLLATION_COMMANDS,
            964,
        );
    });
}

#[test]
fn collation_reads_reference_in_memory() {
    on_worker(|| replay(Store::in_memory().unwrap(), COLLATION_READS, 999));
}

#[test]
fn collation_reads_reference_on_mako() {
    on_worker(|| {
        let directory = tempfile::tempdir().unwrap();
        replay(Store::open(directory.path()).unwrap(), COLLATION_READS, 999);
    });
}

#[test]
fn collation_options_reference_in_memory() {
    on_worker(|| replay(Store::in_memory().unwrap(), COLLATION_OPTIONS, 1016));
}

#[test]
fn collation_options_reference_on_mako() {
    on_worker(|| {
        let directory = tempfile::tempdir().unwrap();
        replay(
            Store::open(directory.path()).unwrap(),
            COLLATION_OPTIONS,
            1016,
        );
    });
}

#[test]
fn aggregate_metadata_reference_in_memory() {
    on_worker(|| replay(Store::in_memory().unwrap(), AGGREGATE_METADATA, 2016));
}

#[test]
fn aggregate_metadata_reference_on_mako() {
    on_worker(|| {
        let directory = tempfile::tempdir().unwrap();
        replay(
            Store::open(directory.path()).unwrap(),
            AGGREGATE_METADATA,
            2016,
        );
    });
}

#[test]
fn find_metadata_reference_in_memory() {
    on_worker(|| replay(Store::in_memory().unwrap(), FIND_METADATA, 2188));
}

#[test]
fn find_metadata_reference_on_mako() {
    on_worker(|| {
        let directory = tempfile::tempdir().unwrap();
        replay(Store::open(directory.path()).unwrap(), FIND_METADATA, 2188);
    });
}

#[test]
fn competing_sorts_reference_in_memory() {
    on_worker(|| replay(Store::in_memory().unwrap(), COMPETING_SORTS, 784));
}

#[test]
fn competing_sorts_reference_on_mako() {
    on_worker(|| {
        let directory = tempfile::tempdir().unwrap();
        replay(Store::open(directory.path()).unwrap(), COMPETING_SORTS, 784);
    });
}

#[test]
fn record_ids_reference_in_memory() {
    on_worker(|| replay(Store::in_memory().unwrap(), RECORD_IDS, 1534));
}

#[test]
fn record_ids_reference_on_mako() {
    on_worker(|| {
        let directory = tempfile::tempdir().unwrap();
        replay(Store::open(directory.path()).unwrap(), RECORD_IDS, 1534);
    });
}

#[test]
fn find_sort_ties_reference_in_memory() {
    on_worker(|| replay(Store::in_memory().unwrap(), FIND_SORT_TIES, 756));
}

#[test]
fn find_sort_ties_reference_on_mako() {
    on_worker(|| {
        let directory = tempfile::tempdir().unwrap();
        replay(Store::open(directory.path()).unwrap(), FIND_SORT_TIES, 756);
    });
}

#[test]
fn return_keys_reference_in_memory() {
    on_worker(|| replay(Store::in_memory().unwrap(), RETURN_KEYS, 1359));
}

#[test]
fn return_keys_reference_on_mako() {
    on_worker(|| {
        let directory = tempfile::tempdir().unwrap();
        replay(Store::open(directory.path()).unwrap(), RETURN_KEYS, 1359);
    });
}

#[test]
fn wildcard_reads_reference_in_memory() {
    on_worker(|| replay(Store::in_memory().unwrap(), WILDCARD_READS, 2115));
}

#[test]
fn wildcard_reads_reference_on_mako() {
    on_worker(|| {
        let directory = tempfile::tempdir().unwrap();
        replay(Store::open(directory.path()).unwrap(), WILDCARD_READS, 2115);
    });
}

#[test]
fn wildcard_indexes_reference_in_memory() {
    on_worker(|| replay(Store::in_memory().unwrap(), WILDCARD_INDEXES, 1713));
}

#[test]
fn wildcard_indexes_reference_on_mako() {
    on_worker(|| {
        let directory = tempfile::tempdir().unwrap();
        replay(
            Store::open(directory.path()).unwrap(),
            WILDCARD_INDEXES,
            1713,
        );
    });
}

#[test]
fn tailable_reference_in_memory() {
    on_worker(|| replay(Store::in_memory().unwrap(), TAILABLE, 444));
}

#[test]
fn tailable_reference_on_mako() {
    on_worker(|| {
        let directory = tempfile::tempdir().unwrap();
        replay(Store::open(directory.path()).unwrap(), TAILABLE, 444);
    });
}

#[test]
fn map_reduce_reference_in_memory() {
    on_worker(|| replay(Store::in_memory().unwrap(), MAP_REDUCE, 842));
}

#[test]
fn map_reduce_reference_on_mako() {
    on_worker(|| {
        let directory = tempfile::tempdir().unwrap();
        replay(Store::open(directory.path()).unwrap(), MAP_REDUCE, 842);
    });
}

#[test]
fn js_accumulator_reference_in_memory() {
    on_worker(|| replay(Store::in_memory().unwrap(), JS_ACCUMULATOR, 230));
}

#[test]
fn js_accumulator_reference_on_mako() {
    on_worker(|| {
        let directory = tempfile::tempdir().unwrap();
        replay(Store::open(directory.path()).unwrap(), JS_ACCUMULATOR, 230);
    });
}

#[test]
fn javascript_reference_in_memory() {
    on_worker(|| replay(Store::in_memory().unwrap(), JAVASCRIPT, 210));
}

#[test]
fn javascript_reference_on_mako() {
    on_worker(|| {
        let directory = tempfile::tempdir().unwrap();
        replay(Store::open(directory.path()).unwrap(), JAVASCRIPT, 210);
    });
}

#[test]
fn apply_ops_reference_in_memory() {
    on_worker(|| replay(Store::in_memory().unwrap(), APPLY_OPS, 737));
}

#[test]
fn apply_ops_reference_on_mako() {
    on_worker(|| {
        let directory = tempfile::tempdir().unwrap();
        replay(Store::open(directory.path()).unwrap(), APPLY_OPS, 737);
    });
}

#[test]
fn authentication_reference_in_memory() {
    on_worker(|| replay(Store::in_memory().unwrap(), AUTHENTICATION, 716));
}

#[test]
fn authentication_reference_on_mako() {
    on_worker(|| {
        let directory = tempfile::tempdir().unwrap();
        replay(Store::open(directory.path()).unwrap(), AUTHENTICATION, 716);
    });
}

#[test]
fn user_commands_reference_in_memory() {
    on_worker(|| replay(Store::in_memory().unwrap(), USER_COMMANDS, 1381));
}

#[test]
fn user_commands_reference_on_mako() {
    on_worker(|| {
        let directory = tempfile::tempdir().unwrap();
        replay(Store::open(directory.path()).unwrap(), USER_COMMANDS, 1381);
    });
}

#[test]
fn role_commands_reference_in_memory() {
    on_worker(|| replay(Store::in_memory().unwrap(), ROLE_COMMANDS, 1913));
}

#[test]
fn role_commands_reference_on_mako() {
    on_worker(|| {
        let directory = tempfile::tempdir().unwrap();
        replay(Store::open(directory.path()).unwrap(), ROLE_COMMANDS, 1913);
    });
}

#[test]
fn profiler_reference_in_memory() {
    on_worker(|| replay(Store::in_memory().unwrap(), PROFILER, 1190));
}

#[test]
fn profiler_reference_on_mako() {
    on_worker(|| {
        let directory = tempfile::tempdir().unwrap();
        replay(Store::open(directory.path()).unwrap(), PROFILER, 1190);
    });
}

#[test]
fn capped_conversion_reference_in_memory() {
    on_worker(|| replay(Store::in_memory().unwrap(), CAPPED_CONVERSION, 1117));
}

#[test]
fn capped_conversion_reference_on_mako() {
    on_worker(|| {
        let directory = tempfile::tempdir().unwrap();
        replay(
            Store::open(directory.path()).unwrap(),
            CAPPED_CONVERSION,
            1117,
        );
    });
}

#[test]
fn capped_collections_reference_in_memory() {
    on_worker(|| replay(Store::in_memory().unwrap(), CAPPED_COLLECTIONS, 1582));
}

#[test]
fn capped_collections_reference_on_mako() {
    on_worker(|| {
        let directory = tempfile::tempdir().unwrap();
        replay(
            Store::open(directory.path()).unwrap(),
            CAPPED_COLLECTIONS,
            1582,
        );
    });
}

#[test]
fn feature_commands_reference_in_memory() {
    on_worker(|| replay(Store::in_memory().unwrap(), FEATURE_COMMANDS, 1398));
}

#[test]
fn feature_commands_reference_on_mako() {
    on_worker(|| {
        let directory = tempfile::tempdir().unwrap();
        replay(
            Store::open(directory.path()).unwrap(),
            FEATURE_COMMANDS,
            1398,
        );
    });
}

#[test]
fn cluster_parameters_reference_in_memory() {
    on_worker(|| replay(Store::in_memory().unwrap(), CLUSTER_PARAMETERS, 1059));
}

#[test]
fn cluster_parameters_reference_on_mako() {
    on_worker(|| {
        let directory = tempfile::tempdir().unwrap();
        replay(
            Store::open(directory.path()).unwrap(),
            CLUSTER_PARAMETERS,
            1059,
        );
    });
}

#[test]
fn server_status_reference_in_memory() {
    on_worker(|| replay(Store::in_memory().unwrap(), SERVER_STATUS, 486));
}

#[test]
fn server_status_reference_on_mako() {
    on_worker(|| {
        let directory = tempfile::tempdir().unwrap();
        replay(Store::open(directory.path()).unwrap(), SERVER_STATUS, 486);
    });
}

#[test]
fn server_admin_reference_in_memory() {
    on_worker(|| replay(Store::in_memory().unwrap(), SERVER_ADMIN, 853));
}

#[test]
fn server_admin_reference_on_mako() {
    on_worker(|| {
        let directory = tempfile::tempdir().unwrap();
        replay(Store::open(directory.path()).unwrap(), SERVER_ADMIN, 853);
    });
}

#[test]
fn backup_commands_reference_in_memory() {
    on_worker(|| replay(Store::in_memory().unwrap(), BACKUP_COMMANDS, 559));
}

#[test]
fn backup_commands_reference_on_mako() {
    on_worker(|| {
        let directory = tempfile::tempdir().unwrap();
        replay(Store::open(directory.path()).unwrap(), BACKUP_COMMANDS, 559);
    });
}

#[test]
fn compaction_reference_in_memory() {
    on_worker(|| replay(Store::in_memory().unwrap(), COMPACTION, 981));
}

#[test]
fn compaction_reference_on_mako() {
    on_worker(|| {
        let directory = tempfile::tempdir().unwrap();
        replay(Store::open(directory.path()).unwrap(), COMPACTION, 981);
    });
}

#[test]
fn reindex_reference_in_memory() {
    on_worker(|| replay(Store::in_memory().unwrap(), REINDEX, 305));
}

#[test]
fn reindex_reference_on_mako() {
    on_worker(|| {
        let directory = tempfile::tempdir().unwrap();
        replay(Store::open(directory.path()).unwrap(), REINDEX, 305);
    });
}

#[test]
fn commit_quorum_reference_in_memory() {
    on_worker(|| replay(Store::in_memory().unwrap(), COMMIT_QUORUM, 726));
}

#[test]
fn commit_quorum_reference_on_mako() {
    on_worker(|| {
        let directory = tempfile::tempdir().unwrap();
        replay(Store::open(directory.path()).unwrap(), COMMIT_QUORUM, 726);
    });
}

#[test]
fn sharding_commands_reference_in_memory() {
    on_worker(|| replay(Store::in_memory().unwrap(), SHARDING_COMMANDS, 1226));
}

#[test]
fn sharding_commands_reference_on_mako() {
    on_worker(|| {
        let directory = tempfile::tempdir().unwrap();
        replay(
            Store::open(directory.path()).unwrap(),
            SHARDING_COMMANDS,
            1226,
        );
    });
}

#[test]
fn deployment_wire_reference_in_memory() {
    on_worker(|| replay(Store::in_memory().unwrap(), DEPLOYMENT_WIRE, 1103));
}

#[test]
fn deployment_wire_reference_on_mako() {
    on_worker(|| {
        let directory = tempfile::tempdir().unwrap();
        replay(
            Store::open(directory.path()).unwrap(),
            DEPLOYMENT_WIRE,
            1103,
        );
    });
}

#[test]
fn router_commands_reference_in_memory() {
    on_worker(|| replay(Store::in_memory().unwrap(), ROUTER_COMMANDS, 2520));
}

#[test]
fn router_commands_reference_on_mako() {
    on_worker(|| {
        let directory = tempfile::tempdir().unwrap();
        replay(
            Store::open(directory.path()).unwrap(),
            ROUTER_COMMANDS,
            2520,
        );
    });
}

#[test]
fn replica_commands_reference_in_memory() {
    on_worker(|| replay(Store::in_memory().unwrap(), REPLICA_COMMANDS, 1598));
}

#[test]
fn replica_commands_reference_on_mako() {
    on_worker(|| {
        let directory = tempfile::tempdir().unwrap();
        replay(
            Store::open(directory.path()).unwrap(),
            REPLICA_COMMANDS,
            1598,
        );
    });
}

#[test]
fn text_explain_reference_in_memory() {
    on_worker(|| replay(Store::in_memory().unwrap(), TEXT_EXPLAIN, 1703));
}

#[test]
fn text_explain_reference_on_mako() {
    on_worker(|| {
        let directory = tempfile::tempdir().unwrap();
        replay(Store::open(directory.path()).unwrap(), TEXT_EXPLAIN, 1703);
    });
}

#[test]
fn text_commands_reference_in_memory() {
    on_worker(|| replay(Store::in_memory().unwrap(), TEXT_COMMANDS, 1416));
}

#[test]
fn text_commands_reference_on_mako() {
    on_worker(|| {
        let directory = tempfile::tempdir().unwrap();
        replay(Store::open(directory.path()).unwrap(), TEXT_COMMANDS, 1416);
    });
}

#[test]
fn text_aggregate_reference_in_memory() {
    on_worker(|| replay(Store::in_memory().unwrap(), TEXT_AGGREGATE, 876));
}

#[test]
fn text_aggregate_reference_on_mako() {
    on_worker(|| {
        let directory = tempfile::tempdir().unwrap();
        replay(Store::open(directory.path()).unwrap(), TEXT_AGGREGATE, 876);
    });
}

#[test]
fn text_options_reference_in_memory() {
    on_worker(|| replay(Store::in_memory().unwrap(), TEXT_OPTIONS, 1003));
}

#[test]
fn text_options_reference_on_mako() {
    on_worker(|| {
        let directory = tempfile::tempdir().unwrap();
        replay(Store::open(directory.path()).unwrap(), TEXT_OPTIONS, 1003);
    });
}

#[test]
fn text_languages_reference_in_memory() {
    on_worker(|| replay(Store::in_memory().unwrap(), TEXT_LANGUAGES, 1989));
}

#[test]
fn text_languages_reference_on_mako() {
    on_worker(|| {
        let directory = tempfile::tempdir().unwrap();
        replay(Store::open(directory.path()).unwrap(), TEXT_LANGUAGES, 1989);
    });
}

#[test]
fn text_query_reference_in_memory() {
    on_worker(|| replay(Store::in_memory().unwrap(), TEXT_QUERY, 760));
}

#[test]
fn text_query_reference_on_mako() {
    on_worker(|| {
        let directory = tempfile::tempdir().unwrap();
        replay(Store::open(directory.path()).unwrap(), TEXT_QUERY, 760);
    });
}

#[test]
fn text_catalog_reference_in_memory() {
    on_worker(|| replay(Store::in_memory().unwrap(), TEXT_CATALOG, 360));
}

#[test]
fn text_catalog_reference_on_mako() {
    on_worker(|| {
        let directory = tempfile::tempdir().unwrap();
        replay(Store::open(directory.path()).unwrap(), TEXT_CATALOG, 360);
    });
}

#[test]
fn text_indexes_reference_in_memory() {
    on_worker(|| replay(Store::in_memory().unwrap(), TEXT_INDEXES, 912));
}

#[test]
fn text_indexes_reference_on_mako() {
    on_worker(|| {
        let directory = tempfile::tempdir().unwrap();
        replay(Store::open(directory.path()).unwrap(), TEXT_INDEXES, 912);
    });
}

#[test]
fn near_options_reference_in_memory() {
    on_worker(|| replay(Store::in_memory().unwrap(), NEAR_OPTIONS, 718));
}

#[test]
fn near_options_reference_on_mako() {
    on_worker(|| {
        let directory = tempfile::tempdir().unwrap();
        replay(Store::open(directory.path()).unwrap(), NEAR_OPTIONS, 718);
    });
}

#[test]
fn near_commands_reference_in_memory() {
    on_worker(|| replay(Store::in_memory().unwrap(), NEAR_COMMANDS, 725));
}

#[test]
fn near_commands_reference_on_mako() {
    on_worker(|| {
        let directory = tempfile::tempdir().unwrap();
        replay(Store::open(directory.path()).unwrap(), NEAR_COMMANDS, 725);
    });
}

#[test]
fn geo_near_reference_in_memory() {
    on_worker(|| replay(Store::in_memory().unwrap(), GEO_NEAR, 719));
}

#[test]
fn geo_near_reference_on_mako() {
    on_worker(|| {
        let directory = tempfile::tempdir().unwrap();
        replay(Store::open(directory.path()).unwrap(), GEO_NEAR, 719);
    });
}

#[test]
fn near_find_reference_in_memory() {
    on_worker(|| replay(Store::in_memory().unwrap(), NEAR_FIND, 607));
}

#[test]
fn near_find_reference_on_mako() {
    on_worker(|| {
        let directory = tempfile::tempdir().unwrap();
        replay(Store::open(directory.path()).unwrap(), NEAR_FIND, 607);
    });
}

#[test]
fn geo_indexes_reference_in_memory() {
    on_worker(|| replay(Store::in_memory().unwrap(), GEO_INDEXES, 1499));
}

#[test]
fn geo_indexes_reference_on_mako() {
    on_worker(|| {
        let directory = tempfile::tempdir().unwrap();
        replay(Store::open(directory.path()).unwrap(), GEO_INDEXES, 1499);
    });
}

#[test]
fn geo_predicates_reference_in_memory() {
    on_worker(|| replay(Store::in_memory().unwrap(), GEO_PREDICATES, 1959));
}

#[test]
fn geo_predicates_reference_on_mako() {
    on_worker(|| {
        let directory = tempfile::tempdir().unwrap();
        replay(Store::open(directory.path()).unwrap(), GEO_PREDICATES, 1959);
    });
}

#[test]
fn search_indexes_reference_in_memory() {
    on_worker(|| replay(Store::in_memory().unwrap(), SEARCH_INDEXES, 985));
}

#[test]
fn search_indexes_reference_on_mako() {
    on_worker(|| {
        let directory = tempfile::tempdir().unwrap();
        replay(Store::open(directory.path()).unwrap(), SEARCH_INDEXES, 985);
    });
}

#[test]
fn deployment_stages_reference_in_memory() {
    on_worker(|| replay(Store::in_memory().unwrap(), DEPLOYMENT_STAGES, 1441));
}

#[test]
fn deployment_stages_reference_on_mako() {
    on_worker(|| {
        let directory = tempfile::tempdir().unwrap();
        replay(
            Store::open(directory.path()).unwrap(),
            DEPLOYMENT_STAGES,
            1441,
        );
    });
}

#[test]
fn dbcheck_reference_in_memory() {
    on_worker(|| replay(Store::in_memory().unwrap(), DB_CHECK, 795));
}

#[test]
fn dbcheck_reference_on_mako() {
    on_worker(|| {
        let directory = tempfile::tempdir().unwrap();
        replay(Store::open(directory.path()).unwrap(), DB_CHECK, 795);
    });
}

#[test]
fn gated_commands_reference_in_memory() {
    on_worker(|| replay(Store::in_memory().unwrap(), GATED_COMMANDS, 536));
}

#[test]
fn gated_commands_reference_on_mako() {
    on_worker(|| {
        let directory = tempfile::tempdir().unwrap();
        replay(Store::open(directory.path()).unwrap(), GATED_COMMANDS, 536);
    });
}

#[test]
fn split_vector_reference_in_memory() {
    on_worker(|| replay(Store::in_memory().unwrap(), SPLIT_VECTOR, 719));
}

#[test]
fn split_vector_reference_on_mako() {
    on_worker(|| {
        let directory = tempfile::tempdir().unwrap();
        replay(Store::open(directory.path()).unwrap(), SPLIT_VECTOR, 719);
    });
}

#[test]
fn query_controls_reference_in_memory() {
    on_worker(|| replay(Store::in_memory().unwrap(), QUERY_CONTROLS, 901));
}

#[test]
fn query_controls_reference_on_mako() {
    on_worker(|| {
        let directory = tempfile::tempdir().unwrap();
        replay(Store::open(directory.path()).unwrap(), QUERY_CONTROLS, 901);
    });
}

#[test]
fn query_sources_reference_in_memory() {
    on_worker(|| replay(Store::in_memory().unwrap(), QUERY_SOURCES, 1349));
}

#[test]
fn query_sources_reference_on_mako() {
    on_worker(|| {
        let directory = tempfile::tempdir().unwrap();
        replay(Store::open(directory.path()).unwrap(), QUERY_SOURCES, 1349);
    });
}

#[test]
fn plan_cache_filters_reference_in_memory() {
    on_worker(|| replay(Store::in_memory().unwrap(), PLAN_CACHE_FILTERS, 865));
}

#[test]
fn plan_cache_filters_reference_on_mako() {
    on_worker(|| {
        let directory = tempfile::tempdir().unwrap();
        replay(
            Store::open(directory.path()).unwrap(),
            PLAN_CACHE_FILTERS,
            865,
        );
    });
}

#[test]
fn plan_cache_stats_reference_in_memory() {
    on_worker(|| replay(Store::in_memory().unwrap(), PLAN_CACHE_STATS, 334));
}

#[test]
fn plan_cache_stats_reference_on_mako() {
    on_worker(|| {
        let directory = tempfile::tempdir().unwrap();
        replay(
            Store::open(directory.path()).unwrap(),
            PLAN_CACHE_STATS,
            334,
        );
    });
}

#[test]
fn index_stats_reference_in_memory() {
    on_worker(|| replay(Store::in_memory().unwrap(), INDEX_STATS, 265));
}

#[test]
fn index_stats_reference_on_mako() {
    on_worker(|| {
        let directory = tempfile::tempdir().unwrap();
        replay(Store::open(directory.path()).unwrap(), INDEX_STATS, 265);
    });
}

#[test]
fn catalog_stage_reference_in_memory() {
    on_worker(|| replay(Store::in_memory().unwrap(), CATALOG_STAGE, 384));
}

#[test]
fn catalog_stage_reference_on_mako() {
    on_worker(|| {
        let directory = tempfile::tempdir().unwrap();
        replay(Store::open(directory.path()).unwrap(), CATALOG_STAGE, 384);
    });
}

#[test]
fn validate_reference_in_memory() {
    on_worker(|| replay(Store::in_memory().unwrap(), VALIDATE, 254));
}

#[test]
fn validate_reference_on_mako() {
    on_worker(|| {
        let directory = tempfile::tempdir().unwrap();
        replay(Store::open(directory.path()).unwrap(), VALIDATE, 254);
    });
}

#[test]
fn validate_metadata_reference_in_memory() {
    on_worker(|| replay(Store::in_memory().unwrap(), VALIDATE_METADATA, 171));
}

#[test]
fn validate_metadata_reference_on_mako() {
    on_worker(|| {
        let directory = tempfile::tempdir().unwrap();
        replay(
            Store::open(directory.path()).unwrap(),
            VALIDATE_METADATA,
            171,
        );
    });
}

#[test]
fn densify_reference_in_memory() {
    on_worker(|| replay(Store::in_memory().unwrap(), DENSIFY, 1124));
}

#[test]
fn densify_reference_on_mako() {
    on_worker(|| {
        let directory = tempfile::tempdir().unwrap();
        replay(Store::open(directory.path()).unwrap(), DENSIFY, 1124);
    });
}

#[test]
fn conversion_errors_reference_in_memory() {
    on_worker(|| replay(Store::in_memory().unwrap(), CONVERSION_ERRORS, 448));
}

#[test]
fn conversion_errors_reference_on_mako() {
    on_worker(|| {
        let directory = tempfile::tempdir().unwrap();
        replay(
            Store::open(directory.path()).unwrap(),
            CONVERSION_ERRORS,
            448,
        );
    });
}

#[test]
fn conversion_types_reference_in_memory() {
    on_worker(|| replay(Store::in_memory().unwrap(), CONVERSION_TYPES, 1036));
}

#[test]
fn conversion_types_reference_on_mako() {
    on_worker(|| {
        let directory = tempfile::tempdir().unwrap();
        replay(
            Store::open(directory.path()).unwrap(),
            CONVERSION_TYPES,
            1036,
        );
    });
}

#[test]
fn sort_ties_reference_in_memory() {
    on_worker(|| replay(Store::in_memory().unwrap(), SORT_TIES, 216));
}

#[test]
fn sort_ties_reference_on_mako() {
    on_worker(|| {
        let directory = tempfile::tempdir().unwrap();
        replay(Store::open(directory.path()).unwrap(), SORT_TIES, 216);
    });
}

#[test]
fn window_ranked_reference_in_memory() {
    on_worker(|| replay(Store::in_memory().unwrap(), WINDOW_RANKED, 683));
}

#[test]
fn window_ranked_reference_on_mako() {
    on_worker(|| {
        let directory = tempfile::tempdir().unwrap();
        replay(Store::open(directory.path()).unwrap(), WINDOW_RANKED, 683);
    });
}

#[test]
fn window_calculus_reference_in_memory() {
    on_worker(|| replay(Store::in_memory().unwrap(), WINDOW_CALCULUS, 741));
}

#[test]
fn window_calculus_reference_on_mako() {
    on_worker(|| {
        let directory = tempfile::tempdir().unwrap();
        replay(Store::open(directory.path()).unwrap(), WINDOW_CALCULUS, 741);
    });
}

#[test]
fn window_covariance_reference_in_memory() {
    on_worker(|| replay(Store::in_memory().unwrap(), WINDOW_COVARIANCE, 447));
}

#[test]
fn window_covariance_reference_on_mako() {
    on_worker(|| {
        let directory = tempfile::tempdir().unwrap();
        replay(
            Store::open(directory.path()).unwrap(),
            WINDOW_COVARIANCE,
            447,
        );
    });
}

#[test]
fn window_statistics_reference_in_memory() {
    on_worker(|| replay(Store::in_memory().unwrap(), WINDOW_STATISTICS, 270));
}

#[test]
fn window_statistics_reference_on_mako() {
    on_worker(|| {
        let directory = tempfile::tempdir().unwrap();
        replay(
            Store::open(directory.path()).unwrap(),
            WINDOW_STATISTICS,
            270,
        );
    });
}

#[test]
fn range_window_reference_in_memory() {
    on_worker(|| replay(Store::in_memory().unwrap(), RANGE_WINDOW, 366));
}

#[test]
fn range_window_reference_on_mako() {
    on_worker(|| {
        let directory = tempfile::tempdir().unwrap();
        replay(Store::open(directory.path()).unwrap(), RANGE_WINDOW, 366);
    });
}

#[test]
fn window_selection_reference_in_memory() {
    on_worker(|| replay(Store::in_memory().unwrap(), WINDOW_SELECTION, 406));
}

#[test]
fn window_selection_reference_on_mako() {
    on_worker(|| {
        let directory = tempfile::tempdir().unwrap();
        replay(
            Store::open(directory.path()).unwrap(),
            WINDOW_SELECTION,
            406,
        );
    });
}

#[test]
fn moving_average_reference_in_memory() {
    on_worker(|| replay(Store::in_memory().unwrap(), MOVING_AVERAGE, 233));
}

#[test]
fn moving_average_reference_on_mako() {
    on_worker(|| {
        let directory = tempfile::tempdir().unwrap();
        replay(Store::open(directory.path()).unwrap(), MOVING_AVERAGE, 233);
    });
}

#[test]
fn shift_reference_in_memory() {
    on_worker(|| replay(Store::in_memory().unwrap(), SHIFT, 120));
}

#[test]
fn shift_reference_on_mako() {
    on_worker(|| {
        let directory = tempfile::tempdir().unwrap();
        replay(Store::open(directory.path()).unwrap(), SHIFT, 120);
    });
}

#[test]
fn window_reference_in_memory() {
    on_worker(|| replay(Store::in_memory().unwrap(), WINDOW, 583));
}

#[test]
fn window_reference_on_mako() {
    on_worker(|| {
        let directory = tempfile::tempdir().unwrap();
        replay(Store::open(directory.path()).unwrap(), WINDOW, 583);
    });
}

#[test]
fn fill_reference_in_memory() {
    on_worker(|| replay(Store::in_memory().unwrap(), FILL, 350));
}

#[test]
fn fill_reference_on_mako() {
    on_worker(|| {
        let directory = tempfile::tempdir().unwrap();
        replay(Store::open(directory.path()).unwrap(), FILL, 350);
    });
}

#[test]
fn bucket_auto_reference_in_memory() {
    on_worker(|| replay(Store::in_memory().unwrap(), BUCKET_AUTO, 353));
}

#[test]
fn bucket_auto_reference_on_mako() {
    on_worker(|| {
        let directory = tempfile::tempdir().unwrap();
        replay(Store::open(directory.path()).unwrap(), BUCKET_AUTO, 353);
    });
}

#[test]
fn merge_reference_in_memory() {
    on_worker(|| replay(Store::in_memory().unwrap(), MERGE, 182));
}

#[test]
fn merge_reference_on_mako() {
    on_worker(|| {
        let directory = tempfile::tempdir().unwrap();
        replay(Store::open(directory.path()).unwrap(), MERGE, 182);
    });
}

#[test]
fn out_reference_in_memory() {
    on_worker(|| replay(Store::in_memory().unwrap(), OUT, 118));
}

#[test]
fn out_reference_on_mako() {
    on_worker(|| {
        let directory = tempfile::tempdir().unwrap();
        replay(Store::open(directory.path()).unwrap(), OUT, 118);
    });
}

#[test]
fn graph_lookup_reference_in_memory() {
    on_worker(|| replay(Store::in_memory().unwrap(), GRAPH, 144));
}

#[test]
fn graph_lookup_reference_on_mako() {
    on_worker(|| {
        let directory = tempfile::tempdir().unwrap();
        replay(Store::open(directory.path()).unwrap(), GRAPH, 144);
    });
}

#[test]
fn union_with_reference_in_memory() {
    on_worker(|| replay(Store::in_memory().unwrap(), UNION, 136));
}

#[test]
fn union_with_reference_on_mako() {
    on_worker(|| {
        let directory = tempfile::tempdir().unwrap();
        replay(Store::open(directory.path()).unwrap(), UNION, 136);
    });
}

#[test]
fn redact_reference_in_memory() {
    on_worker(|| replay(Store::in_memory().unwrap(), REDACT, 167));
}

#[test]
fn redact_reference_on_mako() {
    on_worker(|| {
        let directory = tempfile::tempdir().unwrap();
        replay(Store::open(directory.path()).unwrap(), REDACT, 167);
    });
}

#[test]
fn sample_reference_in_memory() {
    on_worker(|| replay(Store::in_memory().unwrap(), SAMPLE, 82));
}

#[test]
fn sample_reference_on_mako() {
    on_worker(|| {
        let directory = tempfile::tempdir().unwrap();
        replay(Store::open(directory.path()).unwrap(), SAMPLE, 82);
    });
}

#[test]
fn metadata_reference_in_memory() {
    on_worker(|| replay(Store::in_memory().unwrap(), METADATA, 32));
}

#[test]
fn metadata_reference_on_mako() {
    on_worker(|| {
        let directory = tempfile::tempdir().unwrap();
        replay(Store::open(directory.path()).unwrap(), METADATA, 32);
    });
}

#[test]
fn coll_stats_stage_reference_in_memory() {
    on_worker(|| replay(Store::in_memory().unwrap(), STATS, 139));
}

#[test]
fn coll_stats_stage_reference_on_mako() {
    on_worker(|| {
        let directory = tempfile::tempdir().unwrap();
        replay(Store::open(directory.path()).unwrap(), STATS, 139);
    });
}
