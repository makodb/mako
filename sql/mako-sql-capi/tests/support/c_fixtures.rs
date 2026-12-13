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
    text64_reentry_error: "text64-reentry-error" {
        bind_1: "bind-1",
        bind_2: "bind-2",
        bind_3: "bind-3",
        bind_4: "bind-4",
        result_1: "result-1",
        result_2: "result-2",
        result_3: "result-3",
        result_4: "result-4",
    },
    text64_reentry: "text64-reentry" {
        bind_1: "bind-1",
        bind_2: "bind-2",
        bind_3: "bind-3",
        bind_4: "bind-4",
        result_1: "result-1",
        result_2: "result-2",
        result_3: "result-3",
        result_4: "result-4",
    },
    text64_reentry_inputs: "text64-reentry-inputs" {
        bind_1: "bind-1",
        bind_1_bom: "bind-1-bom",
        bind_1_quote: "bind-1-quote",
        bind_1_nul: "bind-1-nul",
        bind_1_wide: "bind-1-wide",
        bind_2: "bind-2",
        bind_2_bom: "bind-2-bom",
        bind_2_quote: "bind-2-quote",
        bind_2_nul: "bind-2-nul",
        bind_2_wide: "bind-2-wide",
        bind_3: "bind-3",
        bind_3_bom: "bind-3-bom",
        bind_3_quote: "bind-3-quote",
        bind_3_nul: "bind-3-nul",
        bind_3_wide: "bind-3-wide",
        bind_4: "bind-4",
        bind_4_bom: "bind-4-bom",
        bind_4_quote: "bind-4-quote",
        bind_4_nul: "bind-4-nul",
        bind_4_wide: "bind-4-wide",
        result_1: "result-1",
        result_1_bom: "result-1-bom",
        result_1_quote: "result-1-quote",
        result_1_nul: "result-1-nul",
        result_1_wide: "result-1-wide",
        result_2: "result-2",
        result_2_bom: "result-2-bom",
        result_2_quote: "result-2-quote",
        result_2_nul: "result-2-nul",
        result_2_wide: "result-2-wide",
        result_3: "result-3",
        result_3_bom: "result-3-bom",
        result_3_quote: "result-3-quote",
        result_3_nul: "result-3-nul",
        result_3_wide: "result-3-wide",
        result_4: "result-4",
        result_4_bom: "result-4-bom",
        result_4_quote: "result-4-quote",
        result_4_nul: "result-4-nul",
        result_4_wide: "result-4-wide",
    },
    text64_nested: "text64-nested" {
        group_2: "2",
        group_3: "3",
        group_4: "4",
    },
    text64_storage: "text64-storage" {
        bind_1: "bind-1",
        bind_2: "bind-2",
        bind_3: "bind-3",
        bind_4: "bind-4",
        result_1: "result-1",
        result_2: "result-2",
        result_3: "result-3",
        result_4: "result-4",
    },
    bind_zeroblob_lifecycle: "bind-zeroblob-lifecycle" {
        all: "all",
    },
    bind_zeroblob_storage: "bind-zeroblob-storage" {
        write: "write",
        reentry: "reentry",
        clear: "clear",
    },
    logical_checkpoint: "logical-checkpoint" {
        idle: "idle",
        transaction: "transaction",
        reader: "reader",
        peer: "peer",
        attachment: "attachment",
    },
    synchronous_controls: "synchronous-controls" {
        levels: "levels",
        schemas: "schemas",
        transaction: "transaction",
        connection: "connection",
        prepared: "prepared",
    },
    trace_trace: "trace-trace" {
        mask0: "mask0",
        mask1: "mask1",
        mask2: "mask2",
        mask3: "mask3",
        mask4: "mask4",
        mask5: "mask5",
        mask6: "mask6",
        mask7: "mask7",
        mask8: "mask8",
        mask9: "mask9",
        mask10: "mask10",
        mask11: "mask11",
        mask12: "mask12",
        mask13: "mask13",
        mask14: "mask14",
        mask15: "mask15",
        disabled_null: "disabled-null",
        late_profile: "late-profile",
        nested_stmt: "nested-stmt",
        nested_profile: "nested-profile",
        replace_stmt: "replace-stmt",
        replace_row: "replace-row",
        disable_stmt: "disable-stmt",
        close_busy: "close-busy",
        close_v2: "close-v2",
        triggers: "triggers",
        errors: "errors",
        cold: "cold",
    },
    trace_extended: "trace-extended" {
        inspect: "inspect",
        trigger_when: "trigger-when",
        trigger_case: "trigger-case",
        trigger_recursive: "trigger-recursive",
        never_step: "never-step",
        explain: "explain",
        explain_plan: "explain-plan",
        automatic_reset: "automatic-reset",
    },
    trace_interrupt: "trace-interrupt" {
        interrupt_stmt: "interrupt-stmt",
        interrupt_row: "interrupt-row",
        interrupt_profile: "interrupt-profile",
    },
    trace_internal: "trace-internal" {
        cold_create: "cold-create",
        warm_create: "warm-create",
        index: "index",
        view: "view",
        trigger: "trigger",
        alter: "alter",
        reopen_read: "reopen-read",
    },
    trace_alter: "trace-alter" {
        add_basic: "add-basic",
        add_related: "add-related",
        add_unique: "add-unique",
        add_temp: "add-temp",
        add_attached: "add-attached",
        add_temp_trigger: "add-temp-trigger",
        add_rollback: "add-rollback",
        add_savepoint: "add-savepoint",
        add_check: "add-check",
        add_twice: "add-twice",
        rename_table: "rename-table",
        rename_column: "rename-column",
        drop_column: "drop-column",
    },
    trace_lifecycle: "trace-lifecycle" {
        two_rows: "two-rows",
        nested: "nested",
        replace: "replace",
        disable: "disable",
        close_busy: "close-busy",
        close_v2: "close-v2",
        interrupt: "interrupt",
        prepare_sibling: "prepare-sibling",
        nested_all: "nested-all",
        prepare_sibling_all: "prepare-sibling-all",
    },
    trace_reentry: "trace-reentry" {
        add_basic: "add-basic",
        add_related: "add-related",
        add_rollback: "add-rollback",
        add_savepoint: "add-savepoint",
    },
    trace_alter_interrupt: "trace-alter-interrupt" {
        main: "main",
        temp_table: "temp-table",
        temp_trigger: "temp-trigger",
        explicit_temp_table: "explicit-temp-table",
    },
    trace_attached: "trace-attached" {
        add_attached: "add-attached",
        add_attached_quoted: "add-attached-quoted",
    },
    trace_reentry_metadata: "trace-reentry-metadata" {
        index: "index",
        view: "view",
    },
    trace_reopen_lifecycle: "trace-reopen-lifecycle" {
        two_rows: "two-rows",
        nested: "nested",
        replace: "replace",
        disable: "disable",
        close_busy: "close-busy",
        interrupt: "interrupt",
        prepare_sibling: "prepare-sibling",
        nested_all: "nested-all",
        prepare_sibling_all: "prepare-sibling-all",
    },
    trace_reopen_metadata: "trace-reopen-metadata" {
        index: "index",
        view: "view",
    },
    trace_reopen_index: "trace-reopen-index" {
        automatic: "automatic",
        automatic_two: "automatic-two",
        without_rowid: "without-rowid",
        expression: "expression",
    },
    trace_reopen_index_enabled: "trace-reopen-index-enabled" {
        automatic: "automatic",
        automatic_two: "automatic-two",
        without_rowid: "without-rowid",
        expression: "expression",
    },
    trace_reopen_unresolved: "trace-reopen-unresolved" {
        immediate: "immediate",
        retained: "retained",
        reset: "reset",
    },
    trace_alter_validation: "trace-alter-validation" {
        new_valid: "new-valid",
        new_invalid: "new-invalid",
        existing_invalid: "existing-invalid",
        ignore_check: "ignore-check",
        generated_valid: "generated-valid",
        generated_invalid: "generated-invalid",
        strict_valid: "strict-valid",
        strict_invalid: "strict-invalid",
        temp: "temp",
        unrelated_invalid: "unrelated-invalid",
        transaction: "transaction",
    },
    trace_schema_retry: "trace-schema-retry" {
        peer_ddl: "peer-ddl",
        reentry: "reentry",
        interrupt: "interrupt",
    },
    main_rollback_publication: "main-rollback-publication" {
        commit: "commit",
        prior_ddl: "prior-ddl",
        savepoint: "savepoint",
        rollback: "rollback",
        next_rollback: "next-rollback",
    },
    secondary_rollback_publication: "secondary-rollback-publication" {
        temp_commit: "temp-commit",
        temp_prior_ddl: "temp-prior-ddl",
        temp_savepoint: "temp-savepoint",
        temp_rollback: "temp-rollback",
        temp_next_rollback: "temp-next-rollback",
        attached_commit: "attached-commit",
        attached_prior_ddl: "attached-prior-ddl",
        attached_savepoint: "attached-savepoint",
        attached_rollback: "attached-rollback",
        attached_next_rollback: "attached-next-rollback",
    },
    trace_alter_rollback_reprepare: "trace-alter-rollback-reprepare" {
        transaction: "transaction",
        transaction_temp: "transaction-temp",
        transaction_attached: "transaction-attached",
    },
    trace_alter_rollback_commit: "trace-alter-rollback-commit" {
        transaction_commit: "transaction-commit",
        transaction_temp_commit: "transaction-temp-commit",
        transaction_attached_commit: "transaction-attached-commit",
    },
    trace_rollback_reload_actions: "trace-rollback-reload-actions" {
        transaction_reentry: "transaction#reentry",
        transaction_interrupt: "transaction#interrupt",
        transaction_temp_reentry: "transaction-temp#reentry",
        transaction_temp_interrupt: "transaction-temp#interrupt",
        transaction_attached_reentry: "transaction-attached#reentry",
        transaction_attached_interrupt: "transaction-attached#interrupt",
    },
    secondary_rollback_intervening_reload: "secondary-rollback-intervening-reload" {
        temp_reload: "temp-reload",
        attached_reload: "attached-reload",
    },
    bind_value: "bind-value" {
        column_ready: "column-ready",
        column_range: "column-range",
        column_active: "column-active",
        column_null_stmt: "column-null-stmt",
        copy_ready: "copy-ready",
        copy_range: "copy-range",
        copy_active: "copy-active",
        copy_null_stmt: "copy-null-stmt",
        callback_ready: "callback-ready",
        callback_range: "callback-range",
        callback_active: "callback-active",
        callback_null_stmt: "callback-null-stmt",
        owned_ready: "owned-ready",
        owned_range: "owned-range",
        owned_active: "owned-active",
        owned_null_stmt: "owned-null-stmt",
        stored_ready: "stored-ready",
        stored_range: "stored-range",
        stored_active: "stored-active",
        stored_null_stmt: "stored-null-stmt",
    },
    bind_blob64: "bind-blob64" {
        narrow: "narrow",
        text: "text",
        text_negative: "text-negative",
        wide: "wide",
    },
    result_blob64: "result-blob64" {
        group_0: "0",
        group_1: "1",
        group_2: "2",
        group_3: "3",
        group_4: "4",
        group_5: "5",
        group_6: "6",
        group_7: "7",
        group_8: "8",
        group_9: "9",
        group_10: "10",
        group_11: "11",
        group_12: "12",
        group_13: "13",
        group_14: "14",
        group_15: "15",
        group_16: "16",
        group_17: "17",
        group_18: "18",
        group_19: "19",
        group_20: "20",
        group_21: "21",
        group_22: "22",
        group_23: "23",
    },
    result_blob_input_order: "result-blob-input-order" {
        group_0: "0",
        group_1: "1",
        group_2: "2",
        group_3: "3",
        group_4: "4",
        group_5: "5",
        group_6: "6",
        group_7: "7",
        group_8: "8",
        group_9: "9",
        group_10: "10",
        group_11: "11",
        group_12: "12",
        group_13: "13",
        group_14: "14",
        group_15: "15",
        group_16: "16",
        group_17: "17",
        group_18: "18",
        group_19: "19",
        group_20: "20",
        group_21: "21",
        group_22: "22",
        group_23: "23",
    },
    result_text_input_order: "result-text-input-order" {
        group_0: "0",
        group_1: "1",
        group_2: "2",
        group_3: "3",
        group_4: "4",
        group_5: "5",
        group_6: "6",
        group_7: "7",
        group_8: "8",
        group_9: "9",
        group_10: "10",
        group_11: "11",
        group_12: "12",
        group_13: "13",
        group_14: "14",
        group_15: "15",
        group_16: "16",
        group_17: "17",
        group_18: "18",
        group_19: "19",
        group_20: "20",
        group_21: "21",
        group_22: "22",
        group_23: "23",
    },
    result_zeroblob: "result-zeroblob" {
        group_0: "0",
        group_1: "1",
        group_2: "2",
        group_3: "3",
        group_4: "4",
        group_5: "5",
        group_6: "6",
        group_7: "7",
    },
    result_error_sibling: "result-error-sibling" {
        group_0_0: "0-0",
        group_0_1: "0-1",
        group_1_0: "1-0",
        group_1_1: "1-1",
    },
    result_error_sibling_temp: "result-error-sibling-temp" {
        group_0_0: "0-0",
        group_0_1: "0-1",
        group_1_0: "1-0",
        group_1_1: "1-1",
    },
    rollback_reader_positions: "rollback-reader-positions" {
        group_0: "0",
        group_1: "1",
        group_2: "2",
        group_3: "3",
        group_4: "4",
        group_5: "5",
        group_6: "6",
        group_7: "7",
        group_8: "8",
        group_9: "9",
        group_10: "10",
        group_11: "11",
    },
    result_error_transactions: "result-error-transactions" {
        group_0: "0",
        group_1: "1",
        group_2: "2",
        group_3: "3",
        group_4: "4",
        group_5: "5",
        group_6: "6",
        group_7: "7",
        group_8: "8",
        group_9: "9",
        group_10: "10",
        group_11: "11",
    },
    compound_scalar: "compound-scalar" {
        all: "all",
    },
    result_error_code: "result-error-code" {
        group_0_0: "0-0",
        group_0_1: "0-1",
        group_1_0: "1-0",
        group_1_1: "1-1",
        group_2_0: "2-0",
        group_2_1: "2-1",
        group_3_0: "3-0",
        group_3_1: "3-1",
    },
    result_value_copy: "result-value-copy" {
        all: "all",
    },
    result_schema_retry: "result-schema-retry" {
        all: "all",
    },
    result_length: "result-length" {
        all: "all",
    },
    result_callback_errors: "result-callback-errors" {
        all: "all",
    },
    result_owner: "result-owner" {
        all: "all",
    },
    aggregate_value_owner: "aggregate-value-owner" {
        all: "all",
    },
    result_value_operations: "result-value-operations" {
        all: "all",
    },
    conversion_owner: "conversion-owner" {
        all: "all",
    },
    aggregate_input_owner: "aggregate-input-owner" {
        all: "all",
    },
    concat_conversion: "concat-conversion" {
        all: "all",
    },
    ordered_compound: "ordered-compound" {
        all: "all",
    },
    unordered_compound: "unordered-compound" {
        all: "all",
    },
    merge_collation: "merge-collation" {
        all: "all",
    },
    bound_length: "bound-length" {
        all: "all",
    },
    bound_length_callbacks: "bound-length-callbacks" {
        all: "all",
    },
    metadata_length: "metadata-length" {
        all: "all",
    },
    metadata_length_history: "metadata-length-history" {
        all: "all",
    },
    explain_metadata: "explain-metadata" {
        all: "all",
    },
    origin_length: "origin-length" {
        all: "all",
    },
    value_length: "value-length" {
        all: "all",
    },
    group_length_callbacks: "group-length-callbacks" {
        all: "all",
    },
    printf_length: "printf-length" {
        all: "all",
    },
    printf_growth: "printf-growth" {
        all: "all",
    },
    printf_numeric_fields: "printf-numeric-fields" {
        all: "all",
    },
    literal_histories: "literal-histories" {
        all: "all",
    },
    literal_ownership: "literal-ownership" {
        all: "all",
    },
    step_diagnostics: "step-diagnostics" {
        all: "all",
    },
    reprepare_diagnostics: "reprepare-diagnostics" {
        all: "all",
    },
    trigger_trace_limits: "trigger-trace-limits" {
        trace_0_64: "trace-0-64",
        trace_0_65: "trace-0-65",
        trace_0_66: "trace-0-66",
        trace_0_67: "trace-0-67",
        trace_0_68: "trace-0-68",
        trace_0_69: "trace-0-69",
        trace_0_70: "trace-0-70",
        trace_0_71: "trace-0-71",
        trace_0_72: "trace-0-72",
        trace_0_73: "trace-0-73",
        trace_0_74: "trace-0-74",
        trace_1_64: "trace-1-64",
        trace_1_65: "trace-1-65",
        trace_1_66: "trace-1-66",
        trace_1_67: "trace-1-67",
        trace_1_68: "trace-1-68",
        trace_1_69: "trace-1-69",
        trace_1_70: "trace-1-70",
        trace_1_71: "trace-1-71",
        trace_1_72: "trace-1-72",
        trace_1_73: "trace-1-73",
        trace_1_74: "trace-1-74",
        trace_2_64: "trace-2-64",
        trace_2_65: "trace-2-65",
        trace_2_66: "trace-2-66",
        trace_2_67: "trace-2-67",
        trace_2_68: "trace-2-68",
        trace_2_69: "trace-2-69",
        trace_2_70: "trace-2-70",
        trace_2_71: "trace-2-71",
        trace_2_72: "trace-2-72",
        trace_2_73: "trace-2-73",
        trace_2_74: "trace-2-74",
        trace_3_64: "trace-3-64",
        trace_3_65: "trace-3-65",
        trace_3_66: "trace-3-66",
        trace_3_67: "trace-3-67",
        trace_3_68: "trace-3-68",
        trace_3_69: "trace-3-69",
        trace_3_70: "trace-3-70",
        trace_3_71: "trace-3-71",
        trace_3_72: "trace-3-72",
        trace_3_73: "trace-3-73",
        trace_3_74: "trace-3-74",
        trace_4_64: "trace-4-64",
        trace_4_65: "trace-4-65",
        trace_4_66: "trace-4-66",
        trace_4_67: "trace-4-67",
        trace_4_68: "trace-4-68",
        trace_4_69: "trace-4-69",
        trace_4_70: "trace-4-70",
        trace_4_71: "trace-4-71",
        trace_4_72: "trace-4-72",
        trace_4_73: "trace-4-73",
        trace_4_74: "trace-4-74",
    },
    trigger_compile_order: "trigger-compile-order" {
        name_0_56: "name-0-56",
        name_0_57: "name-0-57",
        name_0_58: "name-0-58",
        name_0_59: "name-0-59",
        name_0_60: "name-0-60",
        name_0_61: "name-0-61",
        name_0_62: "name-0-62",
        name_1_56: "name-1-56",
        name_1_57: "name-1-57",
        name_1_58: "name-1-58",
        name_1_59: "name-1-59",
        name_1_60: "name-1-60",
        name_1_61: "name-1-61",
        name_1_62: "name-1-62",
        name_2_56: "name-2-56",
        name_2_57: "name-2-57",
        name_2_58: "name-2-58",
        name_2_59: "name-2-59",
        name_2_60: "name-2-60",
        name_2_61: "name-2-61",
        name_2_62: "name-2-62",
        name_3_56: "name-3-56",
        name_3_57: "name-3-57",
        name_3_58: "name-3-58",
        name_3_59: "name-3-59",
        name_3_60: "name-3-60",
        name_3_61: "name-3-61",
        name_3_62: "name-3-62",
        order_0_0: "order-0-0",
        order_0_1: "order-0-1",
        order_1_0: "order-1-0",
        order_1_1: "order-1-1",
        order_2_0: "order-2-0",
        order_2_1: "order-2-1",
        order_3_0: "order-3-0",
        order_3_1: "order-3-1",
        order_4_0: "order-4-0",
        order_4_1: "order-4-1",
        order_5_0: "order-5-0",
        order_5_1: "order-5-1",
        order_6_0: "order-6-0",
        order_6_1: "order-6-1",
        order_7_0: "order-7-0",
        order_7_1: "order-7-1",
    },
    source_expansion: "source-expansion" {
        tables: "tables",
        expansion: "expansion",
        scope: "scope",
        lexical: "lexical",
        shape: "shape",
        order: "order",
        boundaries: "boundaries",
    },
    window_named_depth: "window-named-depth" {
        raw: "raw",
        from: "from",
        view: "view",
        view_parent: "view-parent",
        from_parent: "from-parent",
    },
    window_scalar_sharing: "window-scalar-sharing" { all: "all" },
    window_parent_depth: "window-parent-depth" {
        qualified: "qualified",
        table_star: "table-star",
        qualified_flattened: "qualified-flattened",
        computed_middle: "computed-middle",
        computed_parent: "computed-parent",
        where_parent: "where-parent",
        where_middle: "where-middle",
        join: "join",
        left_join: "left-join",
        materialized: "materialized",
        not_materialized: "not-materialized",
        cte_two_uses: "cte-two-uses",
        compound: "compound",
        limited_middle: "limited-middle",
        limited_parent: "limited-parent",
        distinct_middle: "distinct-middle",
        aggregate_parent: "aggregate-parent",
        stored_qualified: "stored-qualified",
        stored_where: "stored-where",
        compound_middle: "compound-middle",
    },
    window_codegen_depth: "window-codegen-depth" {
        raw: "raw",
        from: "from",
        view: "view",
        view_parent: "view-parent",
        scalar: "scalar",
        scalar_parent: "scalar-parent",
        from_two: "from-two",
        from_three: "from-three",
        cte: "cte",
        cte_parent: "cte-parent",
    },
    scalar_origin: "scalar-origin" {
        metadata: "metadata",
        reprepare: "reprepare",
    },
    view_parameters: "view-parameters" {
        views: "views",
    },
    parser_variables: "parser-variables" {
        direct: "direct",
        views: "views",
    },
    view_parameter_priority: "view-parameter-priority" {
        views: "views",
    },
    expression_functions: "expression-functions" {
        builtin: "builtin",
        override_volatile: "override-volatile",
        override_deterministic: "override-deterministic",
    },
    expression_function_flags: "expression-function-flags" {
        det_first: "det-first",
        volatile_first: "volatile-first",
    },
    expression_function_peers: "expression-function-peers" {
        det_first: "det-first",
        volatile_first: "volatile-first",
    },
    expression_values_segments: "expression-values-segments" {
        direct: "direct",
        from_query: "from",
        view: "view",
        create: "create",
        with_clause: "with",
    },
    expression_values_raw: "expression-values-raw" {
        direct: "direct",
        from_query: "from",
        view: "view",
        create: "create",
        with_clause: "with",
    },
    values_function_flags: "values-function-flags" {
        det_first: "det-first",
        volatile_first: "volatile-first",
    },
    values_syntax: "values-syntax" {
        syntax: "syntax",
    },
    window_arguments: "window-arguments" {
        direct: "direct",
        views: "views",
        names: "names",
    },
    expression_view_budget: "expression-view-budget" {
        select: "select",
        clauses: "clauses",
        writes: "writes",
    },
    expression_cast_collate: "expression-cast-collate" {
        direct: "direct",
        from_query: "from",
        create: "create",
        view: "view",
        view_parent: "view-parent",
    },
    expression_row_values: "expression-row-values" {
        direct: "direct",
        from_query: "from",
        view: "view",
        view_parent: "view-parent",
        create: "create",
    },
    expression_view: "expression-view" {
        cold: "cold",
        primed: "primed",
        create: "create",
    },
    expression_schema: "expression-schema" {
        ddl: "ddl",
    },
    expression_depth: "expression-depth" {
        expressions: "expressions",
        queries: "queries",
        schemas: "schemas",
    },
    sql_length_reprepare: "sql-length-reprepare" {
        comment: "comment",
        spaces: "spaces",
        trailing: "trailing",
        short: "short",
    },
    runtime_limits: "runtime-limits" {
        state: "state",
        sql_length: "sql-length",
        sql_length_primed: "sql-length-primed",
        columns: "columns",
        compound: "compound",
        variables: "variables",
        arguments: "arguments",
        like: "like",
        expression: "expression",
        trigger: "trigger",
        attached: "attached",
        instructions: "instructions",
        length: "length",
    },
    sql_length: "sql-length" {
        cold: "cold",
        warm: "warm",
    },
    sql_length_schema: "sql-length-schema" {
        cold: "cold",
        warm: "warm",
    },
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
