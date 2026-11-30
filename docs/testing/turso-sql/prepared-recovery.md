# SQL recovery after a coordinator crash

Sharding recovery now installs the current routing snapshot into the local
transaction admission view before opening admission. A cold restart after a
completed range move exposed the bug: the process routing cache had version 1
while its admission view still held bootstrap version 0. SQL through the
restarted coordinator returned a routing retry even though another coordinator
could read the recovered data.

Bootstrap fetches routing before local metadata authority is available.
`install_snapshot` correctly refuses publication during that interval. Recovery
previously restored the participant but retained the old local snapshot, and
later polls of the unchanged global version did not republish it. Recovery now
pairs the current cache with the recovered participant before publishing
admission. Existing retained views, ownership checks, prepare protection and
transaction decisions keep their existing contracts. The production change is
in `src/cluster/runtime.rs`; it adds no SQL-specific routing path.

## Histories

The coordinator-crash history moves index objects to owner 1 while table and
catalog objects remain on owner 0. A SQL transaction coordinated by owner 1
increments a row, changes its unique-index key, creates a table and inserts a
single marker. The existing completion pause stops after owner 0 installs
Commit. Test-only journal inspection confirms the saved Commit decision, both
members, owner 0's completed outcome, and owner 1's prepared rows with no local
outcome. The test then kills coordinator 1.

A fresh SQL read while owner 1 is unavailable must fail before returning rows.
After reopening the original durable directory, resolution completes the same
transaction ID as Commit twice. Table scans and forward/reverse index scans
agree, the row increment and marker occur once, and both SQL processors see the
changes. A later increment survives another resolution of the original ID.
The SQL write body is never resubmitted. This schedule uses rollback policy so
the fixture's begin observer captures the actual writer ID.

A separate WAL-policy history restarts a processor after a completed index
move, without a pending SQL write. It compares both processes' current routing
with the restarted node's admission view, reads the complete index and performs
a later write. A surviving participant may still cache an RPC connection to
the killed process. A new schema-read completion can then return UnknownCommit
while checking the coordinator's saved decision. The fixture requires zero
returned rows, resolves that original ID as Commit, and verifies that the old
SQL connection remains fenced with no new capture. Only a fresh connection may
read again. It does not introduce automatic SQL or transport retries.

The initial crash and routing failures remain preserved, including the
version-0/version-1 admission mismatch. An initial post-fix run and the first
qualification attempt treated the uncertain schema read as unconditional
success and failed. The revised test handles the existing outcome contract
explicitly. The successful process logs record whether that branch ran.

## Qualification

Each engine passes seven SQL distributed target cases, including the child
entry point, and four production cases with test hooks disabled. Strict SQL
and shared-KV Clippy and production dependency checks pass. The sharding
component passes 75 tests across its executable targets; its native
Clippy check retains existing warnings. Six native migration cases, eight
durable migration/recovery cases and three RocksDB API migration cases pass.
The upper gate passes 116 stages, including its semantic negative controls.
The second qualification run resumed after correcting a Clippy command that
selected the shared KV package through the SQL workspace. Its source hashes
and staged tree remained unchanged; the passing RocksDB SQL tests were kept.
The native migration command also needed the target's `native-storage` feature
name. Its first invocation ran zero cases and the runner rejected it; the
corrected command ran all six. No passing target was repeated for either
command correction.

The frozen implementation tree is `8920161102e4fcd91a13d88215b12a0f2cb8dfe0` over `702c39fb7e941759f767e2165413f95a0e4fc72e`. Turso remains at the
19-patch tree `031524f8981e909bab945e17e7641671f697f5a8` over upstream
`a574b02af3fd637a620b62525c6b62250c887654`. Final source hashes match the
qualification inputs. The [artifact manifest](prepared-recovery-logs.sha256)
records commands, source copies, test results, process logs, original outcome
identities and hashes of the preserved durable fixtures. Build artifacts live
under `/var/tmp/mako-turso-sql-build`; durable fixture paths are recorded in
the checkpoint JSON inside the build container.

No engine, wire/journal format, commit algorithm or Turso code changes. Full
native SQL, CLI, Turso core/model/corpus and physical sanitizer campaigns were
not repeated for this routing change. This covers one coordinator crash during
partial commit installation and a cold restart after a completed migration.
Crashes before prepare, prepared participant loss, interrupted SQL migration,
active cursor partitions/cancellation, attachments and complete SQLite
compatibility remain open. Next, run the upstream SQL corpus through Mako's
backend; the existing 23,360-pass corpus result uses native Turso storage.
