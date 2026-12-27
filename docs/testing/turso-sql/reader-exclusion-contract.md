# Scoped reader exclusion

SQLite's rollback-journal policies require coordination with readers. A pending
writer prevents new readers while existing readers finish. This checkpoint adds
the bounded shared contract for that behavior. It does not enable a new SQL
journal policy or change native reader admission yet.

The registry owns at most 4096 readers and 4096 exclusion gates. Identities bind
the physical owner, registry incarnation and a nonreused serial. Table/prefix
overlap uses the existing writer-scope rule. Both Pending and Granted gates
block new foreign readers; only Granted active ownership can prepare. Uncertain
ownership remains held until the original physical completion is confirmed.
Reader claims have no timer. Their eventual native guards must remain alive
while any operation can still return data.

Readers in the same original transaction are exempt. A successor can also
present an exact completed-source capability with equal scope. The registry
rejects a changed source, another owner/incarnation, an unconfirmed completion,
or a stale source replaced by a fresh reader. Once a gate owns its exemption,
closing that source does not invalidate the gate. It still cannot admit a new
reader under the old source's identity.

Recovery blocks both existing reads and new admission. Final durable gates are
restored before admission opens, and older reader holders must first drain.
Conflicting, provisional or capacity-exhausted restoration permanently closes
the registry. Repeated completion after recovery has already opened is
idempotent and preserves readers admitted since that opening.

The eight verified decisions check supplied facts. The registry's maps and the
future native ownership binding remain trusted code. Native integration must
check Reserved ownership and register readers under the same mutex, retain the
actual source view while validating its exemption, and release claims only when
all borrowers or the original writer have physically finished. No wire or
durable record format changes in this checkpoint.

## Qualification

Seventeen focused histories cover pending admission, old-reader progress,
source lifetime, stale identities, partial admission on two owners, capacity,
authority loss, prepare, uncertain outcomes and recovery. A failing re-entry
history exposed a repeated-recovery-completion bug before its fix. The focused
suite and strict Clippy pass. The complete upper gate passed 112 stages in
248.343 seconds under its unchanged 300-second limit. It ran 256 protocol
scenarios, 57 workspace tests and 30 sharding tests. All 90 STO decisions verified
with zero errors; all five new semantic controls were rejected as expected.

Five semantic negative controls must reject admitting readers through a pending
gate, granting exclusion over foreign readers, preparing Pending ownership,
exempting an unconfirmed source and releasing a live physical holder. The
source correspondence audit includes the registry and all eight decisions.

Exploratory probes use pinned SQLite 3.50.4 with isolated database directories.
They distinguish fresh and established EXCLUSIVE admission, existing writers,
own retained readers, explicit COMMIT BUSY and autocommit RETURNING completion
BUSY under DELETE and WAL. Earlier probe assertions incorrectly expected DONE
on the first step after an autocommit BUSY. Probe 06 checks rollback, row absence,
caller-driven restart returning ROW, then DONE. Failed logs and fixtures remain
available. These probes guide the upcoming SQL binding; they do not qualify an
implemented DELETE policy.

All 345 upper inputs matched after qualification. Of the preceding WAL-policy
checkpoint's 5267 inputs, 5263 remain unchanged; only the two protocol module
declarations and two upper-gate scripts changed. The new registry and tests are
included in the upper input manifest. Native runtime, public KV, SQL adapter,
Turso and their test sources remain unchanged, so this checkpoint inherits their
[WAL-policy qualification](wal-policy.md). The native binding will rerun the
affected integration suites.

The report is `mako-upper/upper/runs/20261129T205959-_wg0cme7/report.json`, relative
to `/var/tmp/mako-turso-sql-build`. Logs, source identities, probe fixtures and
the complete upper report are hashed in
[reader-exclusion-contract-logs.sha256](reader-exclusion-contract-logs.sha256).

Qualification base: `0fa94424b3ec98f69875580ca133b43af74dc016`.
Commands run inside the build container with Rust 1.97.1:

```sh
export CARGO_TARGET_DIR=/build/mako-upper/upper/target CARGO_BUILD_JOBS=8
cargo test --locked --manifest-path crates/Cargo.toml -p sto-core --features protocol --test protocol_reader_exclusion
cargo clippy --locked --manifest-path crates/Cargo.toml -p sto-core --features protocol --lib --test protocol_reader_exclusion -- -D warnings
BUILD_DIR=/build/mako-upper bash ci/upper.sh --cpus 8
```

Next, bind reader claims to native participant capture and exported-view
lifetimes. Keep reader registration and writer admission serialized. Then add
durable final exclusion and SQL commit preflight, qualifying lost replies,
cleanup, recovery, retained readers and both journal-policy lifecycles before
enabling rollback-style SQL policies.
