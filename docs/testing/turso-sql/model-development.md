# Develop SQL against the logical storage model

Patch 0124 moves the existing in-memory backend into
`testing/logical-model/mod.rs` in the pinned frontend. The logical SQL tests,
the allocation-failure target and the new C API tests share this implementation.
Patch 0125 adds the SQL corpus consumer. Patch 0126 validates the model's
structure and enables integrity checks for that consumer. The 126-patch series
reconstructs `c0454f276d7d56d43741e10d73d5b4116e624290`.

The model implements the frontend's backend, catalog, session and cursor
contracts. It provides whole-image snapshots, version validation, savepoints,
rollback, and controlled errors or I/O yields. The extraction preserves its
behavior; the qualification compares the original and extracted implementation
after formatting and removal of the new visibility annotations.

From the repository root inside the build container:

```sh
SQL_BUILD_DIR=/build bash ci/sql.sh model
SQL_BUILD_DIR=/build bash ci/sql.sh model logical_storage::logical_statement_rollback_keeps_previous_statement
SQL_BUILD_DIR=/build bash ci/sql.sh model-capi
SQL_BUILD_DIR=/build bash ci/sql.sh model-corpus
SQL_BUILD_DIR=/build bash ci/sql.sh model-corpus sqlite-sqltests/savepoint.sqltest
SQL_BUILD_DIR=/build bash ci/sql.sh storage
```

`model` now uses the focused `logical_model_tests` target. It does not compile
the unrelated integration modules. `model-capi` runs public SQLite API calls
against handles backed by the same model. Both commands accept a test-name
filter. `storage` separately checks the SQL tree implementation using its
in-memory `Read` and `Write` provider.

`model-corpus` runs ordinary `.sqltest` files through the same model. With no
paths it runs eight smoke cases for tables, indexes, schema changes, rollback,
triggers, joins, windows and integrity checks. Paths are relative to the frontend's
`sqlite/conformance` directory. The runner supports `:memory:` and isolated
`:temp:` databases, skips physical fixture generation, and enforces query
timeouts. It rejects existing SQLite file fixtures and native MVCC.

| Check | Result |
| --- | --- |
| Existing logical SQL tests in focused target | 226 passed; 22.73 seconds with serial execution and I/O yields enabled |
| New C API tests over the shared model | Three passed; 0.10 seconds |
| Original integration target | Compiles with the shared module |
| Existing statement-mark allocation failures | Six passed using the shared model |
| Corpus adapter tests | Seven passed; 0.15 seconds |
| Five new SQL corpus cases | Passed on the model, native Turso and pinned SQLite |
| Model integrity regression | Six failures reproduced before the correction; all nine integrity tests pass after it |
| Existing corpus slice plus eight smoke cases | All 352 passed on the model in 4.18 seconds |
| Three integrity SQL cases | Passed on the model, native Turso and pinned SQLite; all failed on the previous model runner |
| Shared model consumers after integrity changes | 235 logical/model tests, 31 common tests and 12 C API/model tests passed; six allocation-failure tests passed |
| Patch reconstruction and installed source hashes | Match the qualified source |

These timings exclude compilation. They do not establish an equivalent-coverage
speedup over native Mako tests. The C API cases cover schema/index/savepoint
rollback, statement failure preserving earlier transaction writes, and catalog
errors preserving data. They construct model-backed handles directly; filename
registration and the external C fixture runner remain separate work.

The original 344-case slice passed 327 cases and reported
`model integrity check disabled` for 17. Some STRICT ALTER operations require
that hook internally. Patch 0126 checks catalog ownership, stored tree kinds,
record encoding and duplicate keys in the active transaction image. It preserves
execution errors and reports structural defects without panicking. Selected-tree
checks exclude unrelated data. The frontend then checks SQL constraints and
index membership. The original 17 cases now pass; the checker does not substitute
an unconditional successful result. Fixture rejection,
native-MVCC rejection and a one-second query deadline also pass their negative
checks. The first adapter build failed on a local variable name and remains in
the evidence alongside the corrected build.

The integrity qualification also retains a test import error and two runner
setup mistakes. The first expected count omitted 31 common tests even though
every test passed. The allocation target required its `allocation_metric`
feature. The corrected run reused the passing results and ran the six allocation
cases with the required feature.

The model shares the frontend's index comparator and uses a store-wide commit
version. SQLite differential checks and independent storage tests remain
necessary. Mako integration tests establish actual conflict behavior, sharding,
durability and recovery. These mocks cover two separate interfaces; they are
not a complete replacement for the Mako service under the production SQL adapter.

The scheduling change also releases reader frontend checks from the BLOB native
campaign. The two use different build directories. Native campaigns remain
serialized because they share ports. Collation work follows the reader frontend
checks instead of waiting for its entire native campaign. The old idle-waiter
states were saved, and the test drivers and bounds were retained.

The retained-reader correction now passes its before/fix/after regression and
548 affected integration cases, 1,895 core tests, 18 binding tests, strict
binding lint and 335 C cases with 2,823 observations. The independent live-writer
draft passes 519 C cases and 3,127
observations. Those production drafts still need further qualification and
integration; patch 0124 changes test support only.

[model-development-logs.sha256](model-development-logs.sha256) records the
qualification evidence and preserved preparation failures. The final source
verification covers all 126 patches. The earlier 123-patch verification overlapped
installation and rejected the new files; it is retained as a failed check.

Cold captured binaries and two regenerable cache archives now reside under the
worktree's ignored `build_sql/cold-artifacts` directory. Their original `/build`
paths resolve through symlinks, and each copied file passed a content-hash check.
`sql-artifact-relocation-path-audit-01.json` records the workspace alias needed
inside a replacement build container. All 72 relocated paths also resolve on
the host. This recovered local disk space while retaining the recorded binaries.
