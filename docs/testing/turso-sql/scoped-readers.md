# Native scoped reader ownership

SQL KV capture now registers a reader for its fixed physical table and byte
prefix on every original participant. The native registry serializes registration
with writer reservations under one mutex. It keeps one shared guard per reader
identity, so duplicate capture cannot create two independently releasing owners.
The participant, exported view and each borrowed view share that guard.

Closing or expiring an export removes its lease-registry reference. The reader
claim remains until its last borrower finishes. A participant releases its own
guard when it enters the locked phase and can no longer serve application reads;
an exported view retains its guard independently. Abort and confirmed completion
release any remaining participant hold. Recovery closes reader access and waits
for old borrowers to drain, while cleanup remains available.

Native scope enforcement covers point reads, bounded scans, normalized scan
pages, mutations and writer admission. A scoped capture cannot be relabelled to
another prefix, and an earlier untracked snapshot cannot be retroactively given
a scope. Exported views enforce the same scope. Invalid export access does not
destroy the original view. Authority checks surround operations; reader claims
are never removed merely because a timer elapsed.

The wire appends `CaptureScopedReadView` as action tag 18. Existing tags and
durable formats remain unchanged. Public SQL KV sessions use scoped capture;
the existing native unscoped capture remains available for other clients.
The original all-owner capture and validation barriers still run before access.

Pending and Granted exclusion are still specified by the preceding
[shared contract](reader-exclusion-contract.md). One native test injects a gate
under the shared mutex after a real Reserved writer admission, then checks old
readers, new-reader refusal and namespace isolation. Production exclusion
requests and durable exclusion metadata are not implemented by this checkpoint.
The SQL journal policy remains WAL-compatible.

## Qualification

Two failing native histories preceded fixes. The first demonstrated a scoped
capture reading a foreign key. The second found a participant retaining its
reader claim after entering the locked phase, unnecessarily obstructing recovery.
Both failure logs and database fixtures are retained. Sixteen new native
histories now cover scope, duplicate capture, exported and borrowed lifetimes,
expiry, recovery, pending admission, capacity, lost replies on either owner and
unknown cleanup resolved by the original transaction ID. Focused checks pass.

All 96 native runtime/claim histories and 24 recovery histories pass in fresh
processes, along with strict runtime Clippy. The complete upper gate passed
112 stages in 273.355 seconds under its unchanged 300-second limit. It ran
257 protocol scenarios, 57 workspace tests and 30 sharding tests, with 90 STO
decisions verified and zero errors. All semantic negative controls were rejected
as expected. The standalone source-audit invocation initially lacked the pinned
verifier environment; the complete upper gate supplied and verified that pin.

All 66 public KV histories and 32 Rocks API histories pass. SQL qualification
passes 49 native SQL histories, six SQLite differential cases, 66 SQL-linked KV
histories and strict Clippy. CLI qualification passes one output-failure unit
test, ten process histories with test hooks and nine production process
histories, plus strict Clippy and the production dependency check.

All 5276 frozen inputs and 346 upper inputs matched after qualification. The
upper report is `mako-upper/upper/runs/20261129T211806-dz9tf19_/report.json`,
relative to `/var/tmp/mako-turso-sql-build`. SQL ran in
`runs/20261129T213135-xK8Z09`; CLI ran in `runs/20261129T214047-6LKidj`.
The 155 logs, reports and fixture/source manifests are hashed in
[scoped-readers-logs.sha256](scoped-readers-logs.sha256).
Qualification base: `744e2bf282ed37a71de450c2e689389dd460ab58`.

Mainline was merged before this implementation. The merge is
`744e2bf282ed37a71de450c2e689389dd460ab58`, incorporating
`origin/mako-dev` at `f16933f033ed21e86d266700a6b3cc307a081acb`.
Its runner-artifact changes, Miri inventory checks and quarantine source audit
pass nine focused Python tests and the 46-entry source inventory. The first
Python invocation omitted the inventory module's import path; its log is
retained alongside the corrected invocation.

The qualification uses the merged fresh-process runner, which forwards Cargo's
actual executable artifacts to cross-package fixtures. Native, recovery, KV,
Rocks, SQL and CLI suites run sequentially because native fixtures share fixed
ports. The upper proof gate runs separately in its native-free target directory.
No Turso patch changed in this checkpoint.

Next, persist final reader exclusion alongside its Reserved writer claim and
restore both before admission opens. Bind exclusion requests to the original
participants and exact completed-source capabilities. Then add SQL pre-commit
admission that preserves an explicit transaction on BUSY while matching SQLite's
autocommit rollback behavior. Keep uncertain outcomes tied to their original ID.
