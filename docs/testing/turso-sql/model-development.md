# Develop SQL against the logical storage model

Patch 0124 moves the existing in-memory backend into
`testing/logical-model/mod.rs` in the pinned frontend. The logical SQL tests,
the allocation-failure target and the new C API tests share this implementation.
The 124-patch series reconstructs
`bfa534a2a0ba68e3bc295aadc2e8b3c7c1648f42`.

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
SQL_BUILD_DIR=/build bash ci/sql.sh storage
```

`model` now uses the focused `logical_model_tests` target. It does not compile
the unrelated integration modules. `model-capi` runs public SQLite API calls
against handles backed by the same model. Both commands accept a test-name
filter. `storage` separately checks the SQL tree implementation using its
in-memory `Read` and `Write` provider.

| Check | Result |
| --- | --- |
| Existing logical SQL tests in focused target | 226 passed; 22.73 seconds with serial execution and I/O yields enabled |
| New C API tests over the shared model | Three passed; 0.10 seconds |
| Original integration target | Compiles with the shared module |
| Existing statement-mark allocation failures | Six passed using the shared model |
| Patch reconstruction and installed source hashes | Match the qualified source |

These timings exclude compilation. They do not establish an equivalent-coverage
speedup over native Mako tests. The C API cases cover schema/index/savepoint
rollback, statement failure preserving earlier transaction writes, and catalog
errors preserving data. They construct model-backed handles directly; filename
registration and the external C fixture runner remain separate work.

The model shares the frontend's index comparator and uses a store-wide commit
version. SQLite differential checks and independent storage tests remain
necessary. Mako integration tests establish actual conflict behavior, sharding,
durability and recovery. The SQL corpus does not yet expose a model backend.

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
verification covers all 124 patches. The earlier 123-patch verification overlapped
installation and rejected the new files; it is retained as a failed check.
