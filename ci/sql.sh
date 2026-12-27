#!/usr/bin/env bash
# SQL checks have a separate build and budget from the bounded upper gate.
set -euo pipefail
if [[ ! -f /.dockerenv && ! -f /run/.containerenv ]]; then
    echo 'Run ci/sql.sh inside the Mako build container' >&2
    exit 1
fi
cd "$(dirname "${BASH_SOURCE[0]}")/.."
root="$PWD"
source_dir="${TURSO_SOURCE_DIR:-$root/build_sql/turso}"
sql_build_dir="${SQL_BUILD_DIR:-$root/build_sql}"
mkdir -p "$sql_build_dir/runs"
sql_build_dir="$(cd "$sql_build_dir" && pwd)"
run_dir="$(mktemp -d "$sql_build_dir/runs/$(date -u +%Y%m%dT%H%M%S)-XXXXXX")"
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$sql_build_dir/target}"
export CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-4}"
export MAKO_KV_HISTORY_ENGINE="${SQL_STORAGE_ENGINE:-rocksdb}"
test_features=test-hooks
production_features=()
case "$MAKO_KV_HISTORY_ENGINE" in
    rocksdb) ;;
    masstree)
        test_features=test-hooks,masstree-engine
        production_features=(--features masstree-engine)
        ;;
    *) echo 'SQL_STORAGE_ENGINE must be rocksdb or masstree' >&2; exit 2 ;;
esac
printf '%s\n' "$MAKO_KV_HISTORY_ENGINE" >"$run_dir/storage-engine.txt"

run() {
    local name="$1"
    shift
    echo "sql: $name; $run_dir/$name.log"
    local status=0
    "$@" >"$run_dir/$name.log" 2>&1 || status=$?
    if [[ "$status" != 0 ]]; then
        tail -60 "$run_dir/$name.log"
        return "$status"
    fi
}

turso() { (cd "$source_dir" && "$@"); }
conformance() { (cd "$source_dir/sqlite/conformance" && "$@"); }

build_model_fixture() {
    run model-fixture-library cargo build --locked --manifest-path sql/Cargo.toml \
        -p mako-sql-capi --no-default-features --example c_fixture_model
    mkdir "$run_dir/model-fixture-library"
    cp "$CARGO_TARGET_DIR/debug/examples/libc_fixture_model.so" "$run_dir/model-fixture-library/"
    run model-fixture-dependencies cargo tree --locked --manifest-path sql/Cargo.toml \
        -p mako-sql-capi --no-default-features -e normal,build,dev
    if grep -Eq '(mako-runtime|librocksdb-sys|masstree|srpc)' "$run_dir/model-fixture-dependencies.log"; then
        echo 'SQL C fixture model includes a native runtime dependency' >&2
        exit 1
    fi
    # The fixture builder verifies the pinned source, header and library
    # identity on every run. Compile the reference only when it is absent.
    if [[ ! -f "$sql_build_dir/sqlite-oracle/libsqlite3.so" ]]; then
        run model-fixture-oracle python3 scripts/sql/build_sqlite_oracle.py \
            --output "$sql_build_dir/sqlite-oracle" --build-shared
    fi
}

run compiler rustc --version
if ! grep -q '^rustc 1.97.1 ' "$run_dir/compiler.log"; then
    echo 'Use the Mako Rust 1.97.1 toolchain' >&2
    exit 1
fi

if [[ "${1:-core}" == formal ]]; then
    if [[ $# != 1 ]]; then
        echo 'Usage: bash ci/sql.sh formal' >&2
        exit 2
    fi
    run formal python3 -B scripts/sql/verify_spec.py --output "$run_dir/spec" \
        --cache "$sql_build_dir/mako-upper/proof-tools"
    cat "$run_dir/formal.log"
    exit 0
fi

# Replay the implementation proof boundaries against the installed frontend.
# Use the native link environment and one fresh process per history.
if [[ "${1:-core}" == formal-native ]]; then
    if [[ $# != 1 ]]; then
        echo 'Usage: bash ci/sql.sh formal-native' >&2
        exit 2
    fi
    history=(python3 scripts/run_native_rust_tests.py --manifest sql/Cargo.toml
             --features "$test_features" --timeout 420)
    run formal-capi "${history[@]}" --package mako-sql-capi --test native \
        --case c_statements_keep_mako_alive_after_close_v2_and_unregister \
        --case c_readonly_and_catalog_lifetime_are_preserved \
        --case c_unknown_commit_preserves_identity_and_blocks_replay_after_resolution \
        --case c_embedding_owns_one_runtime_across_catalogs_and_connections
    run formal-session "${history[@]}" --package mako-sql --test native \
        --case sql_catalog_indexes_and_rollback_survive_restarting_both_mako_engines \
        --case sql_savepoints_constraints_and_schema_rollback_share_the_mako_transaction \
        --case sql_writer_commit_keeps_sibling_reader_base_and_own_committed_effects \
        --case sql_explicit_commit_and_rollback_keep_original_read_cursors \
        --case lost_sql_commit_reply_retains_identity_and_never_replays_the_update \
        --case sql_rollback_returning_restores_trigger_effects_and_deferred_foreign_keys \
        --case failed_unique_index_creation_rolls_back_its_catalog_and_preserves_prior_work \
        --case competing_unique_inserts_publish_one_row_and_abort_the_loser
    run formal-distributed "${history[@]}" --package mako-sql --test distributed \
        --case sql_index_participant_crash_before_prepare_aborts_all_changes \
        --case sql_prepared_index_participant_recovers_after_losing_commit_delivery \
        --case sql_uncertain_connection_open_resolves_original_metadata_before_reopening
    grep 'native Rust tests:' "$run_dir"/formal-*.log
    exit 0
fi

# The edit/test loop uses the installed frontend and one combined feature set.
# Keep patch reconstruction, oracle builds and native qualification in other modes.
if [[ "${1:-core}" == dev ]]; then
    if [[ $# -gt 2 || "${2:-}" == -* ]]; then
        echo 'Usage: bash ci/sql.sh dev [test-filter]' >&2
        exit 2
    fi
    if [[ ! -f "$root/build_sql/turso/core/Cargo.toml" ]]; then
        echo 'Prepare the frontend first: python3 scripts/sql/prepare_turso.py' >&2
        exit 1
    fi
    export MAKO_SQLITE_ORACLE="${MAKO_SQLITE_ORACLE:-$sql_build_dir/sqlite-oracle/sqlite3}"
    if [[ ! -x "$MAKO_SQLITE_ORACLE" ]]; then
        echo 'Prepare SQLite once with: bash ci/sql.sh adapter-model-capi' >&2
        exit 1
    fi
    echo 'sql: development tests against the installed frontend and KV mock'
    run dev cargo test --locked --manifest-path sql/Cargo.toml \
        -p mako-sql -p mako-sql-capi --no-default-features \
        --lib --test model "${@:2}" -- --test-threads=1
    if ! grep -Eq 'test result: ok\. [1-9][0-9]* passed;' "$run_dir/dev.log"; then
        echo 'No tests matched the filter' >&2
        exit 1
    fi
    grep -E 'Finished |test result:' "$run_dir/dev.log"
    echo "sql: development tests PASS; $run_dir"
    exit 0
fi
if [[ "${1:-core}" == dev-tcl || "${1:-core}" == dev-c-fixtures || "${1:-core}" == dev-corpus ]]; then
    # Cargo links the installed frontend. Read fixtures from the same checkout.
    source_dir="$root/build_sql/turso"
    if [[ ! -f "$source_dir/core/Cargo.toml" ]]; then
        echo 'Prepare the frontend first: python3 scripts/sql/prepare_turso.py' >&2
        exit 1
    fi
    if [[ "$1" == dev-c-fixtures && ! -f "$sql_build_dir/sqlite-oracle/libsqlite3.so" ]]; then
        echo 'Prepare SQLite first: bash ci/sql.sh adapter-model-capi' >&2
        exit 1
    fi
    echo "sql: $1 against the installed frontend and KV mock"
else
    run source python3 scripts/sql/prepare_turso.py --source "$source_dir" --verify-only
fi

case "${1:-core}" in
    cli)
        run cli-errors cargo test --locked --manifest-path sql/Cargo.toml \
            -p mako-sql-cli --features "$test_features" --bin mako_sql
        run cli python3 scripts/run_native_rust_tests.py --manifest sql/Cargo.toml \
            --package mako-sql-cli --features "$test_features" --test process
        run cli-clippy cargo clippy --locked --manifest-path sql/Cargo.toml \
            -p mako-sql-cli --features "$test_features" --all-targets --no-deps -- -D warnings
        run cli-production python3 scripts/run_native_rust_tests.py --manifest sql/Cargo.toml \
            --package mako-sql-cli "${production_features[@]}" --test process
        run cli-production-dependencies cargo tree --locked --manifest-path sql/Cargo.toml \
            -p mako-sql-cli "${production_features[@]}" -e normal -f '{p} [{f}]'
        if grep -q 'test-hooks' "$run_dir/cli-production-dependencies.log"; then
            echo 'SQL CLI production graph includes failure injection' >&2
            exit 1
        fi
        ;;
    capi)
        capi_production=native
        if [[ "$MAKO_KV_HISTORY_ENGINE" == masstree ]]; then
            capi_production=masstree-engine
        fi
        run capi-errors cargo test --locked --manifest-path sql/Cargo.toml \
            -p mako-sql-capi --lib
        run capi-production cargo build --locked --manifest-path sql/Cargo.toml \
            -p mako-sql-capi --features "$capi_production" --lib
        run capi-production-dependencies cargo tree --locked --manifest-path sql/Cargo.toml \
            -p mako-sql-capi --features "$capi_production" -e normal -f '{p} [{f}]'
        if grep -q 'test-hooks' "$run_dir/capi-production-dependencies.log"; then
            echo 'SQL C API production graph includes failure injection' >&2
            exit 1
        fi
        # Keep the production shared library separate from later test-hook builds.
        mkdir "$run_dir/capi-library"
        cp "$CARGO_TARGET_DIR/debug/libmako_sql_capi.so" "$run_dir/capi-library/"
        run capi-library-identity sha256sum "$run_dir/capi-library/libmako_sql_capi.so"
        run capi-oracle python3 scripts/sql/build_sqlite_oracle.py \
            --output "$sql_build_dir/sqlite-oracle" --build-shared
        export MAKO_SQLITE_ORACLE="$sql_build_dir/sqlite-oracle/sqlite3"
        run capi-utilities python3 scripts/sql/check_capi_utilities.py \
            --sqlite-directory "$sql_build_dir/sqlite-oracle" \
            --frontend "$source_dir" \
            --library "$run_dir/capi-library/libmako_sql_capi.so" \
            --output "$run_dir/capi-utilities"
        run capi-fixtures python3 scripts/sql/build_capi_fixtures.py \
            --sqlite-directory "$sql_build_dir/sqlite-oracle" \
            --frontend "$source_dir" \
            --library "$run_dir/capi-library/libmako_sql_capi.so" \
            --output "$run_dir/capi-fixtures"
        export MAKO_SQL_CAPI_FIXTURES="$run_dir/capi-fixtures/manifest.json"
        export MAKO_SQL_CAPI_C_DRIVER="$run_dir/capi-c-consumer"
        export MAKO_SQL_CAPI_C_OUTPUT="$run_dir/capi-c-consumer-output.log"
        run capi-c-consumer-build cc -std=c11 -Wall -Wextra -Werror \
            sql/mako-sql-capi/tests/c_smoke.c sql/mako-sql-capi/tests/c_scalar.c \
            sql/mako-sql-capi/tests/c_lifecycle.c \
            sql/mako-sql-capi/tests/c_busy_cleanup.c \
            sql/mako-sql-capi/tests/c_failed_open.c \
            sql/mako-sql-capi/tests/c_function_ownership.c \
            sql/mako-sql-capi/tests/c_function_replacement.c \
            sql/mako-sql-capi/tests/c_function_overloads.c \
            sql/mako-sql-capi/tests/c_step_errors.c \
            sql/mako-sql-capi/tests/c_function_resolution.c \
            sql/mako-sql-capi/tests/c_function_determinism.c \
            sql/mako-sql-capi/tests/c_function_access.c \
            sql/mako-sql-capi/tests/c_projection.c \
            sql/mako-sql-capi/tests/c_aggregate.c \
            sql/mako-sql-capi/tests/c_window.c \
            sql/mako-sql-capi/tests/c_window_access.c \
            sql/mako-sql-capi/tests/c_window_allocation.c \
            sql/mako-sql-capi/tests/c_window_ownership.c \
            sql/mako-sql-capi/tests/c_window_queries.c \
            sql/mako-sql-capi/tests/c_window_registration.c \
            sql/mako-sql-capi/tests/c_window_value_allocation.c \
            sql/mako-sql-capi/tests/c_window_values.c \
            sql/mako-sql-capi/tests/c_window_writes.c \
            sql/mako-sql-capi/tests/c_window_commit_visibility.c \
            sql/mako-sql-capi/tests/c_window_nested_codes.c \
            sql/mako-sql-capi/tests/c_window_nested_errors.c \
            sql/mako-sql-capi/tests/c_window_nested_writes.c \
            sql/mako-sql-capi/tests/c_window_ordinary_writes.c \
            sql/mako-sql-capi/tests/c_window_retained_writer.c \
            sql/mako-sql-capi/tests/c_aggregate_allocation.c \
            sql/mako-sql-capi/tests/c_aggregate_ownership.c \
            sql/mako-sql-capi/tests/c_aggregate_replacement.c \
            sql/mako-sql-capi/tests/c_aggregate_registration.c \
            sql/mako-sql-capi/tests/c_aggregate_values.c \
            -I sql/mako-sql-capi/include \
            -I "$sql_build_dir/sqlite-oracle" -L "$run_dir/capi-library" \
            -Wl,-rpath,"$run_dir/capi-library" -lmako_sql_capi -o "$MAKO_SQL_CAPI_C_DRIVER"
        run capi-cxx-header c++ -std=c++17 -Wall -Wextra -Werror -fsyntax-only \
            -x c++ sql/mako-sql-capi/include/mako_sql.h -I "$sql_build_dir/sqlite-oracle"
        run capi-native python3 scripts/run_native_rust_tests.py --manifest sql/Cargo.toml \
            --package mako-sql-capi --features "$test_features" --test native
        run capi-clippy cargo clippy --locked --manifest-path sql/Cargo.toml \
            -p mako-sql-capi --features "$test_features" --all-targets --no-deps -- -D warnings
        ;;
    native-c-fixtures)
        fixture_features=native
        if [[ "$MAKO_KV_HISTORY_ENGINE" == masstree ]]; then
            fixture_features=masstree-engine
        fi
        run native-fixture-build cargo build --locked --manifest-path sql/Cargo.toml \
            -p mako-sql-capi --features "$fixture_features" --lib --example c_fixture_native
        mkdir "$run_dir/native-fixture-binaries"
        cp "$CARGO_TARGET_DIR/debug/libmako_sql_capi.so" \
            "$CARGO_TARGET_DIR/debug/examples/c_fixture_native" "$run_dir/native-fixture-binaries/"
        if [[ ! -f "$sql_build_dir/sqlite-oracle/libsqlite3.so" ]]; then
            run native-fixture-oracle python3 scripts/sql/build_sqlite_oracle.py \
                --output "$sql_build_dir/sqlite-oracle" --build-shared
        fi
        fixture_options=("${@:2}")
        if [[ ${#fixture_options[@]} == 0 ]]; then
            fixture_options=(--specs scripts/sql/capi_collation_cases.json)
        fi
        run native-fixtures python3 scripts/sql/build_capi_fixtures.py \
            --backend native --sqlite-directory "$sql_build_dir/sqlite-oracle" \
            --frontend "$source_dir" \
            --library "$run_dir/native-fixture-binaries/libmako_sql_capi.so" \
            --output "$run_dir/native-fixtures" "${fixture_options[@]}"
        run native-fixture-comparisons python3 scripts/sql/run_capi_fixtures.py \
            --controller "$run_dir/native-fixture-binaries/c_fixture_native" \
            --manifest "$run_dir/native-fixtures/manifest.json" \
            --output "$run_dir/native-fixture-comparisons"
        ;;
    adapter-model)
        run kv-model cargo test --locked --manifest-path crates/Cargo.toml \
            -p mako-kv --no-default-features --test memory_backend -- --test-threads=1
        run adapter-model cargo test --locked --manifest-path sql/Cargo.toml \
            -p mako-sql --no-default-features --lib --test model "${@:2}" -- --test-threads=1
        ;;
    adapter-model-capi)
        if [[ ! -f "$sql_build_dir/sqlite-oracle/libsqlite3.so" || ! -x "$sql_build_dir/sqlite-oracle/sqlite3" ]]; then
            run oracle python3 scripts/sql/build_sqlite_oracle.py \
                --output "$sql_build_dir/sqlite-oracle" --build-shared
        fi
        export MAKO_SQLITE_ORACLE="$sql_build_dir/sqlite-oracle/sqlite3"
        run adapter-model-capi cargo test --locked --manifest-path sql/Cargo.toml \
            -p mako-sql-capi --no-default-features --lib --test model "${@:2}" -- --test-threads=1
        ;;
    dev-tcl|adapter-model-tcl)
        build_model_fixture
        tcl_args=("${@:2}")
        if [[ ${#tcl_args[@]} == 0 ]]; then
            tcl_args=(insert.test unique.test)
        fi
        run sqlite-tcl python3 scripts/sql/run_sqlite_tcl.py \
            --cache "$sql_build_dir/sqlite-tcl" \
            --sqlite-directory "$sql_build_dir/sqlite-oracle" \
            --library "$run_dir/model-fixture-library/libc_fixture_model.so" \
            --output "$run_dir/sqlite-tcl" "${tcl_args[@]}"
        cat "$run_dir/sqlite-tcl.log"
        ;;
    dev-c-fixtures|adapter-model-c-fixtures)
        build_model_fixture
        if [[ "$1" == dev-c-fixtures ]]; then
            fixture_options=()
            for suite in "${@:2}"; do
                fixture_options+=(--suite "$suite")
            done
        else
            fixture_options=("${@:2}")
        fi
        if [[ ${#fixture_options[@]} == 0 ]]; then
            fixture_options=(--suite bindings --suite owners --suite raw-callback)
        fi
        run model-c-fixtures python3 scripts/sql/build_capi_fixtures.py \
            --backend model --sqlite-directory "$sql_build_dir/sqlite-oracle" \
            --frontend "$source_dir" \
            --library "$run_dir/model-fixture-library/libc_fixture_model.so" \
            --output "$run_dir/model-c-fixtures" "${fixture_options[@]}"
        run model-c-fixture-controls python3 scripts/sql/check_capi_model_controls.py \
            --sqlite-directory "$sql_build_dir/sqlite-oracle" --frontend "$source_dir" \
            --library "$run_dir/model-fixture-library/libc_fixture_model.so" \
            --output "$run_dir/model-c-fixture-controls"
        ;;
    adapter-model-corpus|dev-corpus)
        run adapter-model-runner-build cargo build --locked --manifest-path sql/Cargo.toml \
            -p mako-sql-corpus --no-default-features --features model --bin mako_sqltest
        paths=("${@:2}")
        if [[ ${#paths[@]} == 0 ]]; then
            paths=(sqlite-sqltests/logical-model-runner.sqltest
                sqlite-sqltests/logical-model-integrity.sqltest)
        fi
        if [[ "$1" == dev-corpus ]]; then
            paths+=(--output json)
        fi
        run adapter-model-conformance conformance "$CARGO_TARGET_DIR/debug/mako_sqltest" run \
            "${paths[@]}" --backend mako-model --jobs 1 --snapshot-mode no --snapshot-filter __never__
        if [[ "$1" == dev-corpus ]]; then
            # The upstream runner also exits successfully for empty selections.
            python3 - "$run_dir/adapter-model-conformance.log" <<'SUMMARY'
import json
import sys

with open(sys.argv[1]) as log:
    summary = json.load(log)["summary"]
print(f"{summary['passed']} passed, {summary['skipped']} skipped in {summary['duration_ms']} ms")
if summary["passed"] == 0:
    sys.exit("No SQL cases ran successfully. Check paths, filters and skips.")
SUMMARY
        fi
        ;;
    adapter)
        run oracle python3 scripts/sql/build_sqlite_oracle.py \
            --output "$sql_build_dir/sqlite-oracle" --check-transaction-state --build-differential --check-schema-rollback --check-writer-rollback --check-interrupt --check-successor --check-reserved-lifecycle --check-rollback-policy --check-rollback-variants --check-journal-query --check-journal-transitions --check-journal-options --check-constraint-codes --check-readonly --check-attachment-histories
        export MAKO_SQLITE_ORACLE="$sql_build_dir/sqlite-oracle/sqlite3"
        export MAKO_SQLITE_DIFFERENTIAL="$sql_build_dir/sqlite-oracle/sql-differential"
        run adapter-cursors python3 scripts/run_native_rust_tests.py --manifest sql/Cargo.toml \
            --package mako-sql --features "$test_features" --lib
        # Large histories repeat 5,000-row writes and full index checks in debug builds.
        run adapter python3 scripts/run_native_rust_tests.py --manifest sql/Cargo.toml \
            --package mako-sql --features "$test_features" --test native --timeout 600
        run adapter-replication python3 scripts/run_native_rust_tests.py --manifest sql/Cargo.toml \
            --package mako-sql --features "$test_features" --test replication
        run adapter-distributed python3 scripts/run_native_rust_tests.py --manifest sql/Cargo.toml \
            --package mako-sql --features "$test_features" --test distributed
        # Trigger policy matrices execute hundreds of statements in debug builds.
        run adapter-differential python3 scripts/run_native_rust_tests.py --manifest sql/Cargo.toml \
            --package mako-sql --features "$test_features" --test differential --timeout 600
        run adapter-kv python3 scripts/run_native_rust_tests.py --manifest sql/Cargo.toml \
            --package mako-sql --features "$test_features" --test kv_contract
        run adapter-clippy cargo clippy --locked --manifest-path sql/Cargo.toml \
            -p mako-sql --features "$test_features" --all-targets --no-deps -- -D warnings
        ;;
    storage)
        run storage cargo test --locked --manifest-path "$root/crates/Cargo.toml" -p mako-sql-storage
        run storage-clippy cargo clippy --locked --manifest-path "$root/crates/Cargo.toml" \
            -p mako-sql-storage --all-targets -- -D warnings
        ;;
    core)
        run core turso cargo test --locked -p turso_core --lib
        ;;
    model)
        run model turso cargo test --locked -p core_tester --features io_memory_yield \
            --test logical_model_tests "${2:-logical_storage::}" -- --nocapture
        ;;
    model-capi)
        run model-capi turso cargo test --locked -p turso_sqlite3 \
            --test logical_model_tests "${@:2}" -- --nocapture
        ;;
    model-corpus)
        run model-runner-build turso cargo build --locked -p sqltest-sqlite --bin sqltest
        paths=("${@:2}")
        if [[ ${#paths[@]} == 0 ]]; then
            paths=(sqlite-sqltests/logical-model-runner.sqltest
                sqlite-sqltests/logical-model-integrity.sqltest)
        fi
        run model-conformance conformance "$CARGO_TARGET_DIR/debug/sqltest" run \
            "${paths[@]}" --backend model --jobs 1 --snapshot-mode no --snapshot-filter __never__
        ;;
    mako-corpus)
        # Large native suites spend most of their time in the KV request
        # path. Opt in for longer runs without changing the edit/test build.
        corpus_config=()
        case "${SQL_CORPUS_OPTIMIZE:-0}" in
            0) ;;
            1)
                for package in sto-core mako-runtime mako-kv mako-sql mako-sql-storage; do
                    corpus_config+=(--config "profile.dev.package.$package.opt-level=1")
                done
                ;;
            *) echo 'SQL_CORPUS_OPTIMIZE must be 0 or 1' >&2; exit 2 ;;
        esac
        printf '%s\n' "${SQL_CORPUS_OPTIMIZE:-0}" >"$run_dir/corpus-optimize.txt"
        export MAKO_SQL_CORPUS_ROOT="${MAKO_SQL_CORPUS_ROOT:-$sql_build_dir/mako-corpus}"
        # Native Turso generates seed data only. SQL runs through mako_sqltest
        # over Mako, using private writers or immutable shared fixture readers.
        if [[ -z "${MAKO_SQL_CORPUS_DEFAULTS:-}" ]]; then
            generator_target="${SQL_CORPUS_GENERATOR_TARGET_DIR:-$sql_build_dir/target}"
            mkdir -p "$generator_target"
            generator_target="$(cd "$generator_target" && pwd)"
            CARGO_TARGET_DIR="$generator_target" run corpus-fixture-generator-build \
                turso cargo build --locked -p sqltest-sqlite --bin sqltest
            run corpus-fixture-generator-identity sha256sum "$generator_target/debug/sqltest"
            export MAKO_SQL_CORPUS_DEFAULTS="$run_dir/default-fixtures"
            run corpus-fixture-generate "$generator_target/debug/sqltest" generate-db \
                "$MAKO_SQL_CORPUS_DEFAULTS" --seed 42 --user-count 10000
        fi
        MAKO_SQL_CORPUS_DEFAULTS="$(cd "$MAKO_SQL_CORPUS_DEFAULTS" && pwd)"
        export MAKO_SQL_CORPUS_DEFAULTS
        run corpus-fixture-inputs sha256sum "$MAKO_SQL_CORPUS_DEFAULTS/database.db" \
            "$MAKO_SQL_CORPUS_DEFAULTS/database-no-rowidalias.db"
        run corpus-runner-tests cargo test --locked --manifest-path sql/Cargo.toml \
            -p mako-sql-corpus "${production_features[@]}" --bin mako_sqltest -- --test-threads=1
        run corpus-runner-clippy cargo clippy --locked --manifest-path sql/Cargo.toml \
            -p mako-sql-corpus "${production_features[@]}" --all-targets --no-deps -- -D warnings
        run corpus-runner-build cargo build --locked --manifest-path sql/Cargo.toml \
            "${corpus_config[@]}" \
            -p mako-sql-corpus "${production_features[@]}" --bin mako_sqltest
        run corpus-production-dependencies cargo tree --locked --manifest-path sql/Cargo.toml \
            -p mako-sql-cli "${production_features[@]}" -e normal -f '{p} [{f}]'
        if grep -Eq 'mako-sql-corpus|sqltest|test_helper|test-hooks' "$run_dir/corpus-production-dependencies.log"; then
            echo 'SQL production graph includes corpus or test-only dependencies' >&2
            exit 1
        fi
        paths=("${@:2}")
        if [[ ${#paths[@]} == 0 ]]; then
            paths=(sqlite-sqltests turso-sqltests ../../testing/shared-sqltests
                ../../../../sql/mako-sql-corpus/sqltests)
        fi
        run mako-conformance conformance "$CARGO_TARGET_DIR/debug/mako_sqltest" run \
            "${paths[@]}" --backend mako --jobs 1 --snapshot-mode no --snapshot-filter __never__
        ;;
    conformance)
        run runner-build turso cargo build --locked -p sqltest-sqlite --bin sqltest
        run conformance conformance "$CARGO_TARGET_DIR/debug/sqltest" run \
            sqlite-sqltests turso-sqltests ../../testing/shared-sqltests \
            --backend rust --jobs "$CARGO_BUILD_JOBS" \
            --snapshot-mode no --snapshot-filter __never__
        ;;
    oracle)
        run oracle python3 scripts/sql/build_sqlite_oracle.py --output "$sql_build_dir/sqlite-oracle" --check-lifecycle --check-read-view --check-transaction-state --check-schema-rollback --check-writer-rollback --check-interrupt --check-successor --check-reserved-lifecycle --check-rollback-policy --check-rollback-variants --check-journal-query --check-journal-transitions --check-journal-options --check-constraint-codes --check-readonly --check-attachment-histories
        ;;
    prepare-tests)
        run prepare-tests python3 scripts/sql/test_prepare_turso.py
        ;;
    *) echo 'Usage: bash ci/sql.sh {formal|formal-native|dev [test-filter]|dev-corpus [paths...] [--filter pattern]...|dev-c-fixtures [suite...]|dev-tcl [file.test ...]|adapter-model-tcl [file.test ...]|cli|capi|adapter|native-c-fixtures [--suite name|--specs path]|adapter-model [test-filter]|adapter-model-capi [test-filter]|adapter-model-c-fixtures [--suite name|--specs path]|adapter-model-corpus [paths...]|storage|core|model [test-filter]|model-capi [test-filter]|model-corpus [paths...]|mako-corpus [paths...]|conformance|oracle|prepare-tests}' >&2; exit 2 ;;
esac
echo "sql: PASS; $run_dir"
