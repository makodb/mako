# SQLite instruction limits

Patch 0177 enforces `SQLITE_LIMIT_VDBE_OP` in the Turso compiler. The
177-patch series reconstructs tree `1eccfbd656da37822041b594c5984e047e025269`.
The [patch](../../../dependencies/turso/0177-enforce-vdbe-instruction-limits.patch)
changes program construction, foreign key actions, expression translation and
the C tests. The adapter and Mako storage contract are unchanged.

## Behavior

The pinned SQLite 3.50.4 release library requests 1,024 bytes divided by
the size of an opcode on the first allocation. With 24-byte opcodes, a
limit below 42 returns `SQLITE_NOMEM` even for `SELECT 1`. SQLite doubles
the previous capacity on growth. The compiler uses the largest capacity in
the sequence 42, 84, 168, 336, … that fits the connection limit. It counts
instructions after Turso's own column fusion. A trigger or foreign key
subprogram gets its own budget.

Parsing still handles empty input and syntax errors first. The builder checks
the initial request before resolving names. It caps reservation estimates,
checks during expression translation to stop long lists early and checks the
complete program after the epilogue. This bounds the accepted program size.
The compiler can temporarily emit excess instructions between checks, and
the limit does not bound total translation memory.

Lowering the limit leaves an existing program usable. If ALTER TABLE causes
a recompile under a limit of one, both step and reset report `SQLITE_NOMEM`.
The statement works again after the limit increases.

## Oracle comparisons

Before the change the model accepted `SELECT 1` at limits 1 and 40 and
failed all four initial comparison groups. The final fixture adds a trigger
with 25 insert steps and a 501-row VALUES list. It checks rejected writes
leave the destination unchanged, then counts the rows after a successful
retry. The five groups cover 38 observations.

## Allocation differences

In a separate sweep, each query selected the integer literals 1 through N
for N from 1 to 512. For each width, the probe counted EXPLAIN rows and
searched for the smallest accepted limit. On this target the pinned
library's default lookaside pool can supply 1,200 bytes for the first
request, giving it room for 50 instructions. Its availability depends on
other allocations. With `sqlite3_prepare_v2`, 491 of the 512 minimum
limits matched.

| Result columns | Pinned default | Turso | Pinned without lookaside |
| --- | ---: | ---: | ---: |
| 1–38 | 42 | 42 | 42 |
| 39–46 | 42 | 84 | 84 |
| 47–59 | 100 | 84 | 84 |
| 60–80 | 84 | 84 | 84 |
| 81–164 | 168 | 168 | 168 |
| 165–332 | 336 | 336 | 336 |
| 333–512 | 672 | 672 | 672 |

All 512 matched when the reference connection disabled lookaside with
`SQLITE_DBCONFIG_LOOKASIDE`. Repeating the sweep with
`sqlite3_prepare_v3` and `SQLITE_PREPARE_PERSISTENT` also matched all
512. These checks isolate one source of variation. The two compilers can
also generate different instruction counts. For example, EXPLAIN on
`CREATE TABLE kv(a)` reported 30 instructions in SQLite and 20 in Turso.
Both required a limit of 42. Exact thresholds across different plans,
allocator states and build options remain open.

## Verification

| Provider and scope | Cases passed | Matched observations |
| --- | ---: | ---: |
| KV model, limits and related C APIs | 45 | 1,127 |
| Same model library, trigger, recompile, EXPLAIN and BLOB cases | 168 | 1,666 |
| RocksDB native library | 31 | 624 |
| Masstree native library | 31 | 624 |

The new fixture opens a registered database on each provider. The older
`runtime-limits` fixture uses private memory. The counts above include
both kinds of opens. These are targeted comparisons. Distributed recovery
and full SQLite qualification remain separate checks.

The core suite passed 1,906 tests with nine ignored. The C binding passed
23 tests and the SQL components passed 156. Formatting checks, C11 syntax
against the frontend header and strict Clippy for the C binding and owned
SQL and KV targets passed. Dependency warnings remain.

To repeat the focused comparisons inside the prepared build container, run

```sh
SQL_BUILD_DIR=/build bash ci/sql.sh dev-c-fixtures instruction-limit runtime-limits
```

The [evidence manifest](instruction-limit-logs.sha256) includes the
pre-change failures, the initial and expanded fixtures, all three width
probes, verification logs, library identities and native histories.
The `sql-opbudget-*` command records include the build environment and input
hashes. The expanded fixture reused the draft model library after checking
that all Rust changes were identical. This C-only comparison took 1.7
seconds. The initial model build and comparison took 56.5 seconds.
