# Staged completion with surviving readers

`StagedSession::commit_retaining` exports the original base before flushing any
native write, then completes the original transaction once. Its result separates
the operation result, known terminal outcome and optional surviving reader. A
committed reader overlays this attempt's surviving private effects on that base.
A known abort discards those effects and can return the original reader alongside
the operation error. Unknown completion returns no reader and retains the saved
transaction identity for resolution.

Export failure runs the original cleanup without flushing private effects.
Failure during flush rolls back all staged native effects. Combined operation
and cleanup errors retain both messages. A failed retained reader after known
Commit reports `CommittedFailure`; it cannot turn that write into a retryable
abort or an unknown outcome. The exported base confirms the same terminal
outcome before the staged reader is assembled.

`RetainedSession` reuses the existing bounded merge and cursor implementation.
Commit preserves cursor identity, generation and position. Discarding private
effects on abort advances the generation, so an affected cursor must reseek.
The reader has no write-upgrade or recapture method. Its point reads, including
own committed values, check retained authority. An authority failure poisons
subsequent reads; private values cannot bypass it. A later read failure also
cannot change the already completed transaction into `UnknownCommit`.

## Queued ownership

Queued commit/rollback can return the retained completion through one owned
ticket. Polling the ticket never repeats export or commit. Dropping a submitted
completion ticket discards its result and releases its reader after the command
finishes; the committed effects remain committed.

`QueuedReader` moves a completed reader into one command worker without starting
a transaction or a runtime. It has one waiting command slot and exposes checks,
point reads and bounded cursor pages. Queue refusal restores a transferred cursor.
Budget refusal returns the unchanged cursor through the original ticket. Drop
joins owned work and releases the reader. Worker failure reports a read I/O error
with the original identity, rather than an unknown write outcome.

## Qualification

The model suite passed all 28 cases, including eight new retained-completion and
queued-reader histories. They cover own-effect overlays, forward/reverse scans,
cursor continuation, known abort, partial-flush failure, lost commit/abort replies,
export refusal, reader loss after known completion, private-read fencing, repeated
polling, dropped tickets, queue refusal and reader-worker panic.

Twelve relevant two-shard histories passed in fresh processes with synchronous
durable Rocks storage. Six are new and cover committed overlays, rollback and
stale flush, unknown completion and original-identity resolution, an unread owner
restarting before an own-value read, maximum-length binary-key continuation and
queued-reader ownership after writer/backend handles are dropped. Three shared
Rocks/KV runtime cases also passed. Earlier client ownership, optional Masstree
and production executable gates remain recorded in [read-client.md](read-client.md).
This change adds no Masstree snapshot capability.

All 89 upper stages passed in 213.217 seconds under the unchanged 300-second
limit. This includes 202 protocol scenarios, 44 workspace and 30 sharding tests,
61 production protocol proof obligations and all negative controls. Strict KV
and runtime library Clippy, affected-file formatting and `git diff --check`
passed. All recorded production and new-file hashes matched after qualification.

The upper report is
`mako-upper/upper/runs/20261129T114006-fv821u3z/report.json`. Logs remain under
`/var/tmp/mako-turso-sql-build`; relative paths and hashes are in
[staged-retention-logs.sha256](staged-retention-logs.sha256). Commands used
Rust 1.97.1 in the build container:

```sh
export CARGO_TARGET_DIR=/build/mako-target CARGO_BUILD_JOBS=8
cargo test --locked --manifest-path crates/Cargo.toml -p mako-kv --test staged
python3 scripts/run_native_rust_tests.py --manifest crates/Cargo.toml \
  --package mako-kv --features rocksdb-engine,test-hooks --test read_histories \
  --case <selected history>
cargo clippy --locked --manifest-path crates/Cargo.toml -p mako-kv \
  -p mako-runtime --features mako-kv/rocksdb-engine --lib --no-deps -- -D warnings
BUILD_DIR=/build/mako-upper bash ci/upper.sh --cpus 8
```

Turso sources and SQL oracles were unchanged and were not rerun for this KV
checkpoint. There is still no SQL-to-Mako storage adapter. Phase 3 can now build
catalog records and comparison-aware cursors on this qualified read contract.
Later write upgrades require proof of view equivalence; explicit transaction
reservations, remaining frontend lifecycle cases, complete error mapping,
completed-view migration/leader-loss histories and Masstree snapshots remain open.
