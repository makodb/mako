# Writer admission and late replies

A successful participant check can become obsolete while its response is in
transit. The new native history holds the final successful check response,
waits for both original participants to expire, admits a competing Reserved
writer, and then delivers the held reply. The previous client reported Admitted
for that old response even though its claims had already been released.

Scoped admission now measures the entire operation with a monotonic clock,
including periodic maintenance and response delivery. A result arriving at or
after half the native idle interval becomes a Transport error inside the
transaction's failure wrapper. With the current 30-second lease this permits
successful admission only within 15 seconds. The attempt remains poisoned for
its existing abort/resolution path; it never refreshes its original snapshot.
Typed contention and capacity results are subject to the same check.

The participant idle interval and writer claim lease now use one constant.
The idle interval remains 30 seconds, and recovery still makes restored work
immediately eligible for resolution. The elapsed check is a condition for
returning admission, not a new transport timeout. An RPC can still wait for its
configured timeout before returning an error.

This uses the runtime's existing monotonic clock and lease assumptions. The
clock, transport and native adapters remain trusted. The bounded claim rules
and production proofs have not changed.

## Qualification

The real expiry history failed on `fc813242e11ed1db487eebb1ab1b224005721f7d`,
returning Admitted after a competing writer had acquired the same scope. Its
two fixtures, `/tmp/.tmpHSXWIX` and `/tmp/.tmpqYtEoV` inside the build container,
are preserved. It passed with the elapsed check. The final history also checks
that further reads fail on the original attempt and that its cleanup leaves
the competing writer's claims intact.

All 67 runtime/claim tests passed in fresh processes against frozen source.
This includes the preceding 35-second renewal history, abandoned participant
cleanup, unknown outcomes, partial acquisition/completion and durable restart.
Strict runtime/test Clippy and affected-file formatting passed. The complete
upper gate passed 102 stages in 225.414 seconds under its unchanged 300-second
limit. It ran 230 protocol scenarios, 48 workspace tests and 30 sharding tests,
with 77 STO decisions verified and zero errors. All 338 upper inputs and all
251 inputs in the separate frozen manifest matched after qualification.

The separate source manifest records 251 inputs. Its changes from the preceding
checkpoint are the scoped-admission method, the shared timing constant, the new
history and corresponding adapter audit. The preceding checkpoint's full Rocks,
KV, SQL, CLI and recovery regressions remain recorded in
[native writer claims](native-writer-claims.md). This follow-up changes a method
that those public facades do not yet call and preserves the existing idle time.

The upper report is
`mako-upper/upper/runs/20261129T180141-k1tdmo5y/report.json`, relative to
`/var/tmp/mako-turso-sql-build`. Logs, reports, the failure and source manifests
are hashed in [writer-admission-time-logs.sha256](writer-admission-time-logs.sha256).
The qualification base is `fc813242e11ed1db487eebb1ab1b224005721f7d` plus the
recorded hashes. Mainline was fetched at that checkpoint and remains
`f5726dcfb5720d55e41345dfd86d84a00fbc9709`.

Commands ran inside the build container with Rust 1.97.1:

```sh
export CARGO_TARGET_DIR=/build/mako-target CARGO_BUILD_JOBS=8
python3 scripts/run_native_rust_tests.py --manifest crates/Cargo.toml --package mako-runtime --features logging,rocksdb-engine --lib --test writer_claims
cargo clippy --locked --manifest-path crates/Cargo.toml -p mako-runtime --features logging,rocksdb-engine --lib --tests --no-deps -- -D warnings
BUILD_DIR=/build/mako-upper bash ci/upper.sh --cpus 8
```

## Next work

Bind the shared KV API to immutable SQL table/prefix scopes, typed write modes
and mode-aware successors. Enforce scope before private overlay access as well
as before native I/O. Legacy whole-table SQL sessions must take overlapping
claims, and direct SQL reads must capture their view before any data access.
BEGIN IMMEDIATE remains disabled until these paths pass their native and SQL
lifecycle checks. EXCLUSIVE and broader SQLite compatibility remain separate
work in the plan.
