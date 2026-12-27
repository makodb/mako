# Recovery of unprepared retained views

An ordinary Abort request carries the original participant lease. After a
participant restart or leader change, that lease can no longer acknowledge
cleanup. Previously, a retained view that failed before coordinator registration
had no journal entry for outcome resolution. Its coordinator slot and snapshot
pin stayed fenced even after the participant returned.

The regression was reproduced before the fix in
`mako-cancel-before-01.log`. The old snapshot correctly refused further reads,
but rollback returned UnknownCommit after the participant restarted. The failed
fixture remains at `/tmp/mako-kv-history-217674-1795942061979941206` inside the
build container.

Retained-view attempts now keep ordinary Abort as the normal cleanup path. If
it fails before any Prepare was sent, the coordinator saves a registration and
an authoritative Abort. It freezes the known original participants and leases.
Recovery delivers that decision to each participant's available authority,
without opening another read view. Unknown remains Unknown until every required
completion is acknowledged. A configured participant that never acknowledged
OPEN cannot have received an ordinary request and is not in this membership.

This also applies to partial read-view capture and commit failures before
registration succeeds. If a registration acknowledgement was lost, cancellation
retains the original descriptor. It never invents another timestamp or membership
for that attempt. Otherwise, an abort-only descriptor uses the minimum valid
timestamp. No Lock or Prepare uses that descriptor, and Abort publishes no rows.
The existing immutable journal decisions and participant completion transitions
govern this path. A saved or potentially saved Commit cannot enter it.

The participant lane now passes the original OPEN nonce to the native engine
after checking the receiver-minted lease. These are different identities. The
native engine records the durable transaction ID at first execution, allowing
an authoritative Abort to physically discard an executing participant before
acknowledging completion. Matching also requires its original lease and term.
An old completion cannot release a newer attempt's storage or pin.

Completion can arrive before a delayed first ordinary request. The saved abort
tombstone therefore fences both late execution and late Prepare. A restart by
itself supplies no cleanup acknowledgement. A participant must verify the saved
coordinator decision and save its own terminal record.

Uncertain coordinator pins are indexed by transaction ID. Successful resolution
releases only that ID's pins after the completion loop succeeds. A failed
resolution keeps them. Unidentified native panic/fault quarantines remain
separate and cannot be released this way. Local journal failure that prevents
registration still cannot be interpreted as a confirmed abort; unavailable
authority, missing registration and unresolved durability errors remain fenced.

The model cases check identity provenance, abort without Prepare, every partial
completion prefix, restart, and rejection of late Prepare or Commit. Native
qualification covers participant restart, unavailable-owner cleanup and pin
release, delayed first requests, an executing writer, late completion against a
successor, coordinator restart, and remote Raft leader loss. These checks test
the shared KV/runtime contract. They do not enable SQL execution on Mako.

The twenty-four native KV histories passed, including the new unavailable-owner
pin history and updated restart behavior. Two additional histories passed after
adding exact-attempt registration-reply injection. They cover commit failure
before Prepare with a restarted or unavailable participant, and cancellation
after a saved registration loses its acknowledgement. Neither publishes private
rows. The same coordinator slot becomes reusable after confirmed Abort.

All five native `rocks_local` cases passed, including the three new admission,
live-effect and coordinator-restart histories. The remote Raft leader-loss and
migration cases passed. Strict Clippy passed for `mako-kv` and `mako-runtime`,
with and without test hooks, including all targets. The two new protocol cases
and the existing fourteen delivery/2PC cases passed independently.

The final fixed-source upper gate passed all 79 stages in 205.076 seconds under
its unchanged 300-second deadline. All 317 source fingerprints match. It passed
190 distributed STO, 36 workspace and 30 sharding cases, retaining all 53
protocol proof obligations and semantic controls. The report is
`/var/tmp/mako-turso-sql-build/mako-upper/upper/runs/20261129T090224-i53bmjyr/report.json`.
An earlier pass before the final test-hook additions took 209.805 seconds.
Logs and reports are recorded in [unprepared-cleanup-logs.sha256](unprepared-cleanup-logs.sha256).

Commands in the pinned build container:

```sh
export CARGO_TARGET_DIR=/build/mako-target CARGO_BUILD_JOBS=8
python3 scripts/run_native_rust_tests.py --manifest crates/Cargo.toml \
  --package mako-kv --features rocksdb-engine,test-hooks --test read_histories
python3 scripts/run_native_rust_tests.py --manifest crates/Cargo.toml \
  --package mako-runtime --features logging,rocksdb-engine,test-hooks --test rocks_local
python3 scripts/run_native_rust_tests.py --manifest crates/Cargo.toml \
  --package mako-rocksdb --features native-fixtures --test native \
  --case shared_runtime::retained_kv_view_refuses_to_follow_a_new_raft_leader \
  --case shared_runtime::retained_kv_view_holds_migration_until_read_only_completion
cargo clippy --locked --manifest-path crates/Cargo.toml -p mako-kv -p mako-runtime \
  --features logging,rocksdb-engine,test-hooks --all-targets --no-deps -- -D warnings
cargo clippy --locked --manifest-path crates/Cargo.toml -p mako-kv -p mako-runtime \
  --features logging,rocksdb-engine --all-targets --no-deps -- -D warnings
BUILD_DIR=/build/mako-upper bash ci/upper.sh --cpus 8
```

This checkpoint makes abandoned unprepared views resolvable. Automatic retries
for pending sessions remain the next phase 2c step. Until then, an unavailable
owner requires an explicit `Backend::resolve` after authority returns.
