//! Compare each C fixture mode in its own process and durable Mako runtime.
use super::support;
use serde_json::Value;
use std::collections::BTreeSet;
use std::path::PathBuf;
use std::process::{Command, Stdio};

macro_rules! fixtures {
    ($($module:ident: $suite:literal { $($name:ident: $mode:literal),+ $(,)? }),+ $(,)?) => {
        $(mod $module {
            $(#[test]
            fn $name() { super::compare($suite, $mode); })+
        })+

        #[test]
        fn manifest_covers_every_fixture_mode() {
            let (_, manifest) = load_manifest();
            let mut expected = BTreeSet::new();
            $($(expected.insert(($suite.to_owned(), $mode.to_owned()));)+)+
            let actual: BTreeSet<_> = manifest["suites"].as_object().unwrap().iter()
                .flat_map(|(suite, entry)| entry["cases"].as_array().unwrap().iter()
                    .map(move |case| (suite.clone(), case["mode"].as_str().unwrap().to_owned())))
                .collect();
            assert_eq!(actual, expected, "C fixture manifest and native tests differ");
        }
    };
}

fixtures! {
    blob_reopen_readers: "blob-reopen-readers" {
        reader_rollback: "reader-rollback",
        reader_savepoint: "reader-savepoint",
        reader_commit: "reader-commit",
        close_v2: "close-v2",
    },
    blob_reopen_more: "blob-reopen-more" {
        range_error: "range-error",
        readonly_error: "readonly-error",
        busy_close: "busy-close",
        same_row: "same-row",
        same_row_expired: "same-row-expired",
        zero: "zero",
        negative: "negative",
    },
    blob_reopen: "blob-reopen" {
        size: "size",
        missing: "missing",
        integer: "integer",
        null: "null",
        expired_unobserved: "expired-unobserved",
        expired_observed: "expired-observed",
        rollback: "rollback",
        visibility: "visibility",
    },
    blob_reopen_failures: "blob-reopen-failures" {
        missing_auto: "missing-auto",
        integer_auto: "integer-auto",
        null_auto: "null-auto",
        missing_explicit_commit: "missing-explicit-commit",
        missing_explicit_rollback: "missing-explicit-rollback",
        missing_sibling: "missing-sibling",
        missing_readonly: "missing-readonly",
        integer_readonly: "integer-readonly",
    },
    raw_text: "raw-text" {
        blob: "blob",
        cast: "cast",
        bind: "bind",
    },
    raw_format: "raw-format" {
        all: "all",
    },
    raw_callback: "raw-callback" {
        all: "all",
    },
    blob_lifecycle: "blob-lifecycle" {
        basic: "basic",
        readonly: "readonly",
        text: "text",
        sql_update: "sql-update",
        identical_update: "identical-update",
        other_row: "other-row",
        sibling_blob_write: "sibling-blob-write",
        zero_after_update: "zero-after-update",
        close: "close",
        close_v2: "close-v2",
        rollback: "rollback",
        savepoint: "savepoint",
        default_value: "default-value",
        temp: "temp",
        attached: "attached",
    },

    blob_rollback: "blob-rollback" {
        readonly_rollback: "readonly-rollback",
        readonly_savepoint: "readonly-savepoint",
        extended_rollback: "extended-rollback",
        extended_savepoint: "extended-savepoint",
        commit: "commit",
        release: "release",
        readonly_commit: "readonly-commit",
        readonly_release: "readonly-release",
    },

    blob_open_contexts: "blob-open-contexts" {
        cold: "cold",
        foreign_add: "foreign-add",
        foreign_rename: "foreign-rename",
        foreign_recreate: "foreign-recreate",
        null_db: "null-db",
        generated_other: "generated-other",
        generated_target: "generated-target",
    },

    callbacks: "callbacks" {
        default: "default",
        full: "full",
        nested: "nested",
        separate: "separate",
    },
    calls: "calls" {
        step: "step",
        reset: "reset",
        column: "column",
        bind: "bind",
        close_v2: "close_v2",
        changes: "changes",
        prepare: "prepare",
        interrupt: "interrupt",
        blob_read: "blob_read",
        blob_write: "blob_write",
        blob_close: "blob_close",
    },
    bindings: "bindings" {
        all: "all",
    },
    owners: "owners" {
        text: "text",
        blob: "blob",
        range_text: "range-text",
        range_blob: "range-blob",
        null_text: "null-text",
        null_blob: "null-blob",
        negative_text: "negative-text",
        replace_int: "replace-int",
        replace_null: "replace-null",
        replace_double: "replace-double",
        replace_static: "replace-static",
        replace_transient: "replace-transient",
        reentry_text: "reentry-text",
        reentry_blob: "reentry-blob",
        multi_clear: "multi-clear",
        active_clear: "active-clear",
        multi_finalize: "multi-finalize",
    },
    projection: "projection" {
        direct: "direct",
        expressions: "expressions",
        filter: "filter",
        union: "union",
        sorted: "sorted",
        between_rows: "between-rows",
        case: "case",
        coalesce: "coalesce",
        union_expressions: "union-expressions",
        returning: "returning",
    },
    view: "view" {
        clear_query: "clear-query",
        reprepare: "reprepare",
        trigger_count: "trigger-count",
        trigger_reset: "trigger-reset",
        cleanup: "cleanup",
    },
    inspection: "inspection" {
        inspect: "inspect",
        reset_status: "reset-status",
        clear_bindings: "clear-bindings",
    },
    metadata: "metadata" {
        ordinary: "ordinary",
        empty_alias: "empty-alias",
        empty_table: "empty-table",
        reprepare: "reprepare",
        reuse: "reuse",
    },
    table_metadata: "table-metadata" {
        all: "all",
    },
    metadata_histories: "metadata-histories" {
        foreign: "foreign",
        transaction: "transaction",
        savepoint: "savepoint",
        reader: "reader",
        read_callback: "read-callback",
        write_callback: "write-callback",
        returning_callback: "returning-callback",
        rename_reopen: "rename-reopen",
        quoted_inputs: "quoted-inputs",
        uninitialized: "uninitialized",
        constant_first: "constant-first",
        begin_first: "begin-first",
        savepoint_first: "savepoint-first",
        pragma_first: "pragma-first",
        prepare_first: "prepare-first",
        failed_prepare: "failed-prepare",
        begin_cached: "begin-cached",
        constant_cached: "constant-cached",
        pragma_cached: "pragma-cached",
        rollback_cache: "rollback-cache",
        rollback_data_cache: "rollback-data-cache",
        savepoint_cache: "savepoint-cache",
    },
    attached_metadata: "attached-metadata" {
        foreign: "foreign",
        aux_rollback: "aux-rollback",
        main_rollback: "main-rollback",
        temp_rollback: "temp-rollback",
        aux_savepoint: "aux-savepoint",
        aux_data_rollback: "aux-data-rollback",
        aux_data_savepoint: "aux-data-savepoint",
        temp_shadow: "temp-shadow",
        transaction: "transaction",
        main_reader: "main-reader",
        aux_reader: "aux-reader",
        reader: "reader",
        read_only_commit: "read-only-commit",
    },
    lazy_savepoint: "lazy-savepoint" {
        deferred: "deferred",
        explicit: "explicit",
        nested: "nested",
        rolled: "rolled",
        cached: "cached",
        held: "held",
        released: "released",
        duplicate: "duplicate",
        empty: "empty",
        temp_only: "temp-only",
        attached_only: "attached-only",
        deferred_fk: "deferred-fk",
    },
    savepoint_schema: "savepoint-schema" {
        fresh: "fresh",
        cached: "cached",
        prepared: "prepared",
        nested: "nested",
        busy_first: "busy-first",
    },
    failed_schema_retry: "failed-schema-retry" {
        main_query: "main-query",
        main_metadata: "main-metadata",
        aux_query: "aux-query",
        aux_metadata: "aux-metadata",
    },
    aggregate_abort: "aggregate-abort" {
        builtin: "builtin",
        scalar: "scalar",
        aggregate_step: "aggregate-step",
        aggregate_final: "aggregate-final",
        window_step: "window-step",
        window_value: "window-value",
        bounded_step: "bounded-step",
        bounded_value: "bounded-value",
    },
    constraint_codes: "constraint-codes" {
        release: "release",
        release_extended: "release-extended",
        commit: "commit",
        commit_extended: "commit-extended",
    },
}

fn load_manifest() -> (PathBuf, Value) {
    let path = PathBuf::from(
        std::env::var_os("MAKO_SQL_CAPI_FIXTURES")
            .expect("build C fixtures against the production library before this suite"),
    );
    let manifest: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    assert!(manifest["error"].is_null());
    (path, manifest)
}

fn compare(suite: &str, mode: &str) {
    let (path, manifest) = load_manifest();
    let entry = &manifest["suites"][suite];
    let case = entry["cases"]
        .as_array()
        .unwrap()
        .iter()
        .find(|case| case["mode"].as_str() == Some(mode))
        .expect("missing pinned SQLite fixture mode");
    // On failure, unwind while this case still owns the cluster so the shared
    // fixture retains the native history. Every mode has the normal test timeout.
    compare_case(&path, suite, entry, case);
}

fn compare_case(path: &std::path::Path, suite: &str, entry: &Value, case: &Value) {
    let mode = case["mode"].as_str().unwrap();
    let cluster = support::Cluster::new_sql();
    let config = cluster.reopen_config();
    let directory = config.persistence.as_ref().unwrap().directory.clone();
    let config_path = directory.join("c-fixture.json");
    std::fs::write(&config_path, serde_json::to_vec(&config).unwrap()).unwrap();
    let _peer = cluster.release_backend();
    let output = path
        .parent()
        .unwrap()
        .join(format!("{suite}-{mode}-mako.log"));
    // Retain the path before starting the C process. A timeout can kill this
    // test before unwinding prints the shared fixture's preservation message.
    std::fs::write(
        output.with_extension("history.json"),
        serde_json::to_vec(&serde_json::json!({
            "suite": suite,
            "mode": mode,
            "directory": directory.parent().unwrap(),
            "config": config_path,
        }))
        .unwrap(),
    )
    .unwrap();
    let errors = output.with_extension("stderr.log");
    let status = Command::new(entry["binary"].as_str().unwrap())
        .arg(&config_path)
        .arg(mode)
        .stdout(Stdio::from(std::fs::File::create(&output).unwrap()))
        .stderr(Stdio::from(std::fs::File::create(&errors).unwrap()))
        .status()
        .unwrap();
    let text = std::fs::read_to_string(&output).unwrap();
    let mut actual: Vec<Value> = text
        .lines()
        .filter(|line| line.starts_with('{'))
        .map(|line| serde_json::from_str(line).expect("invalid C fixture JSON"))
        .collect();
    if case["optional_overlap"] == true {
        for row in &mut actual {
            row.as_object_mut().unwrap().remove("finished_early");
        }
    }
    let expected = case["expected"].as_array().unwrap();
    if status.success() && &actual == expected {
        println!(
            "C fixture {suite}/{mode}: {} observations match SQLite",
            actual.len()
        );
    } else {
        eprintln!(
            "C fixture {suite}/{mode}: {status}; output {}",
            output.display()
        );
        eprintln!("expected {expected:?}\nactual {actual:?}");
        eprintln!("{}", std::fs::read_to_string(&errors).unwrap());
        panic!("C fixture difference in {suite}/{mode}");
    }
}
