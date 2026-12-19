# Model range scans and VACUUM validation

## Local development

The shared KV test provider copied every table and filtered from the start
of the snapshot on each scan continuation. The staged adapter often asks
this provider for one row at a time. The provider now seeks directly to
the requested range in its immutable snapshot. It takes a private copy
only for pending changes to that alias and table. The new test covers
both directions, neighboring tables, the last possible table ID, mixed
writes and deletes, equal endpoints and inverted ranges.

The [same 50 model cases](threshold-and-stats.md) completed as follows.
Each run used one job and the original 2,000-row planner fixtures.

| Implementation | Passed | Elapsed seconds |
| --- | ---: | ---: |
| Previous model | 50 | 227.72 |
| Bounded model range scans | 50 | 25.14 |
| Bounded scans and one validation pass | 50 | 17.57 |

These are individual debug runs on the same host. The model improvement
does not predict production latency. The [model evidence](mockrange-logs.sha256)
includes the isolated provider and runner.

## Database rebuild

The SQL adapter checked schema-dependent record contents, then the
database checked the same trees again and each tree validated its source
before copying. The new database entry point accepts the frontend validator
and counts rows during the full integrity check. Only after the final
record and ownership check succeeds can any tree change generation.
A standalone tree rebuild still validates its own input. Copying checks
source length and retains the original savepoint and allocation accounting.

The storage regression measured 510 adjacent comparisons on a 256-row
tree before the change and 255 after it. A rejected final record leaves
the writing store untouched. The KV provider passed 13 tests and the
storage package passed 95. Each native engine passed four VACUUM histories
covering restart, interruption, reader retention and format changes.

The first adapter run failed because a test tried to interrupt the 45th
comparison of 20 indexed rows. Only 19 comparisons remain. The test now
interrupts the final comparison. A separate test calibrates the last
in-transaction progress callback on an identical fixture and interrupts
there to check rollback of private replacements and a successful retry.
Both interrupt tests, all 14 library and 54 model tests, and strict
Clippy checks on the changed packages passed.

## Native planner cases

RocksDB passed preservation, replacement and deletion of planner statistics
in 79.01, 80.73 and 83.33 seconds respectively. Masstree exceeded the
90-second query limit in all three cases. The runner can spend additional
time waiting for native work to finish after that limit. No input, timeout
or discovery count changed. The [follow-up measurements](integrity-pages.md)
isolate the cost of prefix scans and cover the successful reruns.

The [rebuild evidence](rebuild-logs.sha256) identifies the original
failure, source manifests, commands, inputs, journals, builds and reruns.
