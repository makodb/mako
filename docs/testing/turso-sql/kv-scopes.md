# Scoped public KV writer admission

`mako-kv` now exposes immutable SQL table/prefix scopes and typed Shared/Reserved
writer admission. The native backend captures a SQL read view before returning
data and acquires a claim before direct mutation, including deletion of an absent
key. An empty prefix covers the whole physical table. The existing `begin_sql`
entry point uses that scope, so it cannot bypass narrower reservations.

Point and range access must stay within the scope. A finite prefix successor is
accepted only as an excluded upper bound. Empty and all-`ff` prefixes support an
unbounded upper end. Checks apply to live sessions, exported readers and the
staging wrapper before private overlay access, including zero-limit scans and
cursor creation. Scoped staging rejects missing or changed provider metadata and
rolls back that candidate. A cleanup failure takes precedence and keeps the
candidate's transaction ID.

Contention and capacity are typed refusals that leave the original reader usable.
They map to `TryAgain`; a changed snapshot maps to `Busy`. Savepoint rollback
retains admitted writer ownership even after every private write is undone.
Reserved writers keep their stronger mode on ordinary writes. Independent Shared
writers still use concurrent OCC transactions. Raw sessions and the Rocks facade
keep their existing behavior.

Completed readers can request a successor with its final writer mode. Admission
checks the old source before and after candidate capture, and verifies the
candidate's exact scope before exposing it. A refused candidate is cleaned up
without replacing the reader. Unknown completion still uses exact-ID resolution
and never replays the SQL body or reactivates the old reader.

## Qualification

The initial native scoped-begin test failed against the unsupported entry point;
its fixture `/tmp/mako-kv-history-977196-1795975785222868271` is preserved inside
the build container. The metadata negative test then demonstrated that a staged
session could be exposed without matching provider metadata. It passed after
candidate validation and cleanup were added. An earlier invocation selected zero
tests because its exact filter omitted the module name; that log is retained but
is not negative evidence.

All 65 native KV histories passed in separate processes. The eight added histories
cover direct calls, overlapping and independent scopes, raw access, retained
readers, mode-aware successors, repeated candidate cleanup, savepoint ownership,
concurrent ordinary writers and unknown completion. One leaves both sessions
idle for 35 seconds after dropping the backend handle, then verifies that the
reservation still blocks its competitor and releases after rollback.

Four scope-bound tests and four staging model histories passed. They cover binary
and maximum-length prefixes, accepted interval containment, metadata mismatch,
typed refusals, private access checks and cleanup identity. Strict KV/test Clippy,
affected-file formatting and diff checks passed.

The complete upper gate passed 102 stages in 228.059 seconds under its unchanged
300-second deadline. It ran 230 protocol scenarios, 56 workspace tests and 30
sharding tests. The report is
`mako-upper/upper/runs/20261129T182849-yhdrsuay/report.json`, relative to
`/var/tmp/mako-turso-sql-build`.

The SQL adapter gate passed 31 native SQL histories, six SQLite differential
histories and all 65 KV histories linked through the SQL workspace, together
with its pinned C oracles and strict Clippy. All 32 Rocks histories passed. CLI
qualification passed its unit test, eight histories with test hooks, seven
production histories and strict Clippy. Its production dependency graph contains
no test hooks. The SQL and CLI runs are `runs/20261129T183400-AStlXj` and
`runs/20261129T184450-lpflo0` under the same build directory.

All 254 frozen inputs and 341 upper inputs matched after these checks. Logs,
reports, source manifests, the negative fixture manifest and both new SQLite
lifecycle probe sources are hashed in
[kv-scopes-logs.sha256](kv-scopes-logs.sha256). The qualification base is
`9871fc0dd9ebc19217a81f04d64368b81423cf9f` plus the recorded source hashes.
Mainline was fetched again and remains
`f5726dcfb5720d55e41345dfd86d84a00fbc9709`.

Commands ran inside the build container with Rust 1.97.1:

```sh
export CARGO_TARGET_DIR=/build/mako-target CARGO_BUILD_JOBS=8 SQL_BUILD_DIR=/build
python3 scripts/run_native_rust_tests.py --manifest crates/Cargo.toml --package mako-kv --features rocksdb-engine,test-hooks --test read_histories
cargo clippy --locked --manifest-path crates/Cargo.toml -p mako-kv --features rocksdb-engine,test-hooks --all-targets --no-deps -- -D warnings
BUILD_DIR=/build/mako-upper bash ci/upper.sh --cpus 8
bash ci/sql.sh adapter
python3 scripts/run_native_rust_tests.py --manifest crates/Cargo.toml --package mako-rocksdb --features native-fixtures --test native
bash ci/sql.sh cli
```

## Remaining transaction-mode work

This adds the public storage contract. BEGIN IMMEDIATE is still disabled in the
SQL frontend. SQL database namespaces must be passed through the new scoped
constructor, and Turso needs an explicit mode hook.

The current API also refuses promotion of an already admitted Shared writer.
SQLite 3.50.4 probes found two cases requiring that extension. BEGIN IMMEDIATE
over an unfinished autocommit INSERT RETURNING succeeds and keeps its writer.
BEGIN IMMEDIATE inside an explicit read transaction reports the nesting error
only after acquiring writer ownership, blocking a competing BEGIN IMMEDIATE. An early
frontend nesting check would change that behavior.

Promotion must therefore preserve an existing writer's private effects and all
Shared claims when acquisition on another owner refuses. A delayed rollback must
not downgrade a later successful reservation. Its bounded rules, native request
sequence and failure histories come next. Fresh failed BEGIN retry and existing
reader staleness have separate oracle cases. EXCLUSIVE reader exclusion, journal
policy and the broader compatibility gates remain open in the
[implementation plan](../../plans/turso-sql.md).
