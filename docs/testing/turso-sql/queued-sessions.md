# Resumable transaction commands

`mako-kv::queued::QueuedSession` owns one staged transaction on a command thread.
Each submission transfers owned arguments and returns a typed ticket. A ticket
can be polled, awaited as a Rust Future, or waited on by a synchronous lifecycle
callback. Repeated pending polls inspect the same result channel. The command
is a one-shot closure and cannot be resubmitted by polling. Consuming a completed
ticket again returns an error.

The native transaction identity is published before snapshot capture. Startup
failure remains attached to that attempt, and later commands do not begin a new
snapshot. Completion registers a waker before checking for a reply. It releases
its lock before invoking the waker. Worker unwind drops the reply sender before
waking, so the consumer sees the disconnected owner and its identity.

One command may wait behind the executing command. A full queue refuses before
submission. Its error therefore permits retrying that submission. A page request
takes an owned cursor from the caller's Option. Accepted work retains it across
yields; queue refusal restores it. The result returns the cursor even when the
page itself refuses a byte budget. Data/key limits are checked before queueing
owned write arguments. A local generation counts attempted writes before
submission, allowing statement cancellation to conservatively detect them.

Commit and rollback are terminal commands. Once one is accepted, later commands
cannot overwrite it. Dropping a ticket discards its reply and does not cancel
accepted effects. Dropping the owner closes the queue, joins its thread and
aborts remaining uncommitted effects. An accepted commit completes through the
original native attempt even if its ticket is discarded. UnknownCommit retains
its identity; resolve uses the shared backend without replaying the body.
The owner retains the backend while outcome resolution is needed. If a user
waker drops the owner inline on its own thread, teardown closes admission and
lets that thread exit instead of attempting to join itself.

This adds a command thread above the existing native affine lane. No native STO
object crosses its owning thread, and no new dependencies enter the default
package. Thread pooling and dispatch overhead remain performance work. SQL
connection setup must not construct this transaction. BEGIN DEFERRED and
savepoints before the first storage read still need lazy SQL-side state in
phase 2d. Turso result delivery is not enabled by these KV tests.

All twenty shared-session model cases passed. Seven new controlled cases cover
100 polls of one paused command, waker delivery, bounded queue refusal without
lost cursor ownership, capture failure without recapture, nested savepoint and
page-budget resumption, lost commit replies, discarded tickets, owner drop and
worker unwind. Paused tests use bounded channels with release on unwind. The
existing thirteen staged/cursor cases and 16,807 short savepoint histories pass
with the same model backend.

Three new two-shard Rocks cases passed in fresh processes. Queued rollback and
cursor ownership preserve earlier data; dropped owner/tickets abort accepted
private work and release the coordinator lane; a lost commit reply resolves as
Commit after another transaction has overwritten both shards. Resolution leaves
those later values intact. The prior checkpoint separately qualified the twenty
existing native histories. Strict Clippy passed for default and native features,
including test hooks and all selected package targets.

Commands in the pinned build container:

```sh
CARGO_TARGET_DIR=/build/mako-upper/upper/target cargo test --locked \
  --manifest-path crates/Cargo.toml -p mako-kv --test staged
export CARGO_TARGET_DIR=/build/mako-target CARGO_BUILD_JOBS=8
python3 scripts/run_native_rust_tests.py --manifest crates/Cargo.toml \
  --package mako-kv --features rocksdb-engine,test-hooks --test read_histories \
  --case queued_commands_preserve_savepoints_and_cursor_ownership_across_shards \
  --case dropped_queued_owner_aborts_accepted_private_effects_and_releases_its_lane \
  --case queued_lost_commit_reply_resolves_without_overwriting_later_writes
cargo clippy --locked --manifest-path crates/Cargo.toml -p mako-kv \
  --features rocksdb-engine,test-hooks --all-targets --no-deps -- -D warnings
BUILD_DIR=/build/mako-upper bash ci/upper.sh --cpus 8
```

The fixed-source upper gate passed all 79 stages in 202.980 seconds under its
unchanged 300-second deadline. All 317 source fingerprints match. It passed
188 distributed STO, 36 workspace and 30 sharding cases with all 53 protocol
proof obligations and semantic controls retained. The report is
`/var/tmp/mako-turso-sql-build/mako-upper/upper/runs/20261129T083755-fpf5l8in/report.json`.
Logs and the report are recorded in [queued-session-logs.sha256](queued-session-logs.sha256).
Unprepared attempts with a lost participant lease still retain their old
fencing/cleanup behavior. Bounded reclamation requires separate qualification
before phase 2c is complete.
