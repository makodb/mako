# Runtime limits draft

The integrated frontend still aborts in `sqlite3_limit`. An isolated draft
replaces that stub with connection-owned limit state and begins enforcing the
limits in SQL preparation and execution. It is not part of the feature
branch's frontend patch series yet.

The reference is the pinned SQLite 3.50.4 library. Its twelve limit categories
are the contract for this checkpoint. SQLite's current
[category list](https://www.sqlite.org/c3ref/c_limit_attached.html) includes
newer categories, so the probes use the pinned header and library.
The [API contract](https://www.sqlite.org/c3ref/limit.html) requires returning the
previous value, leaving a limit unchanged for negative input, and clamping
increases to its compile-time bound.

## Current evidence

The first baseline aborts in all twelve probe groups. The expanded baseline
adds a SQL-length case after schema initialization and enables Turso's
experimental features for ATTACH. It retains the original failures.

The SQL-length checkpoint builds and matches ten reference groups:

- Limit defaults, changes, bounds, invalid categories, connection isolation and
  preservation of prior diagnostics.
- Column counts in SELECT, wildcard expansion, VALUES, CREATE TABLE, CREATE
  INDEX, ORDER BY, GROUP BY, UPDATE and ALTER TABLE.
- Compound SELECT terms, including the zero setting and VALUES distinction.
- Numbered, anonymous, named and mixed bind variables.
- Function argument counts, including functions compiled as control flow.
- LIKE/GLOB pattern byte lengths and the error before a NULL text operand.
- Trigger depth, statement rollback and a subsequent successful write.
- Attachment count, continued use of an existing attachment after lowering
  the limit, and detach.
- SQL text length on cold and initialized connections.

The SQL-length checks also match 68 boundary observations and 16 saved-schema
observations. They cover token boundaries, explicit buffer lengths, first
statement tails, cold schema initialization, cached definitions, a peer's schema
change, repeated refusal, and recovery after raising the limit. A reduced
SQL-length limit prevents adoption of a changed schema cache that another
connection parsed with a higher limit.

The same C consumer compiles against both the pinned SQLite header and the
draft's public header. All 45 parser unit tests, the PostgreSQL frontend check,
and strict C binding Clippy pass. The fifth draft also passes 1,884 core tests,
184 logical-storage models, 48 BLOB tests, the raw-text regression, 18 binding
tests, six provider tests, and strict provider Clippy. The core suite retains
nine existing ignores. Core Clippy has the same 104 errors and one warning as
the baseline; this is not a strict core Clippy pass.

Both Mako engines match the 237 selected observations across the first native
run and one unchanged diagnostic rerun. RocksDB passes in the first run.
Masstree's trigger case fails during catalog initialization, before any SQL-limit
observations, because participant completion times out after a saved Commit.
The copied history resolves to Commit twice with the original participant
endpoints. The unchanged trigger rerun then matches all eight observations.
The initial failed run and history remain retained; recovery and a passing
rerun do not explain the timeout.

## Remaining enforcement

Instruction budget and value/record length still differ in the original probe
groups. The expression group now matches, but the wider expression tests retain
failures. Accepting a setting does not qualify its enforcement.

The expression draft separates SQLite's semantic expression height from the
parser's existing stack guard. It calculates heights with an explicit work
stack, preserves construction-time error tails, and checks nested query
resolution. Planning checks cover used CTEs, recursive CTEs and cached views.
PostgreSQL overrides this SQLite policy. Unused CTEs retain parse-time checks
without incurring resolution checks.

All 288 ordinary-expression observations and 234 query observations in the
first boundary set match SQLite. The extended set matches 1,159 of 1,170
observations. Its eleven differences are one deterministic-function singleton
IN case, one cached scalar-view case, and nine internal CREATE/ALTER schema
cases. A separate fresh-connection view probe confirms the scalar-view gap
both before and after priming the view. These failures remain part of the
qualification record.

Default-limit probes accept 43 nested scalar subqueries and reject 44 in both
SQLite and the draft. Depths 98 and 99 also return the same error and tail.
Depths 100, 999 and 1,000 still hit Turso's earlier stack guard, which changes
the diagnostic and consumed-input position. The default-limit probe therefore
does not pass as a whole.

Both Mako engines pass the expanded 25-check native set, with 791 C
observations per engine, production and fixture builds, and strict owned
SQL/C-API Clippy. The frontend corpus again passes all 24,208 cases with 873
existing skips. The current production source also passes 1,884 core tests,
184 logical-storage models, 45 parser tests, the PostgreSQL check, and strict
AST/parser and C binding Clippy. Core retains nine existing ignored tests.

The stack suite initially passes 15 cases and fails one because it expects 99
nested scalar subqueries to succeed. The pinned reference rejects depths 44,
98 and 99; the pre-expression draft incorrectly accepts them. The corrected
test now uses 43 for the successful scalar-subquery case, and a new test checks
rejection at 44 and 99. Both focused tests pass. Only this test file changed
after the production qualification; the failed suite remains retained.

An additional reprepare probe found a SQL-length gap. The frontend trimmed SQL
before storing the program, so leading and trailing spaces stopped counting when
a schema change forced reprepare. The sixth draft preserves the original input
in all five preparation paths. All 20 saved-SQL and reprepare observations now
match SQLite. The new C consumer also exposed a missing public declaration for
the already exported `sqlite3_column_int`. The public header now includes it,
and the same consumer compiles and matches all 20 observations against that
header. Both engines pass the expanded 22-check native set, including 263 C
observations per engine and strict owned SQL/C-API Clippy. The full frontend
corpus passes 24,208 cases with 873 existing skips. This is a frontend corpus
result; the full Mako corpus remains a separate open check.

Value limits must cover allocation, bindings, callback results, expressions and
encoded rows, with correct failure timing and cleanup.

The parser currently caps expression depth at 100 to protect the recursive
translator's stack. SQLite's default is 1,000. Raising that cap requires stack
safety work and boundary tests. The existing `stacker` feature measures stack
usage; enabling it alone does not grow the parser or translator's stack.
The instruction budget also needs a defined relationship to Turso's own program
representation; matching a reported value does not establish a memory bound.

Prepared statements, schema refresh, views/triggers, callback changes and
default-limit boundaries need additional cases before integration. No full
compatibility inventory entry is closed by this checkpoint.

## Source and records

The draft is `/build/turso-limits-draft` in the development container. Its base
is `39ac8bc68ca8c4388a0386d8e1d5b371c5f08def`, with the same frontend tree as
the integrated 89-patch BLOB/raw-TEXT checkpoint. The directory is mounted at
`/var/tmp/mako-turso-sql-build/turso-limits-draft` on the host.

Records under `/build/logs` retain source hashes, commands and outputs:

| Record | Evidence |
|---|---|
| `sql-limits-draft-base-01.json` | Clean draft base and feature-branch identity |
| `sql-runtime-limits-before-01.json` | Twelve baseline aborts and reference observations |
| `sql-runtime-limits-draft-result-01.json` | First draft; five matching groups and remaining failures |
| `sql-runtime-limits-before-02.json` | Corrected ATTACH setup, initialized SQL-length reference, sixth matching group in the unchanged first draft |
| `sql-runtime-limits-draft-result-02.json` | Eight matching groups, five mismatches, public-header compilation and strict binding Clippy |
| `sql-runtime-limits-checkpoint-01.json` | Exact draft tree, complete patch and qualification identities |
| `sql-limits-mainline-01.json` | Mainline fetch at this checkpoint; already an ancestor |
| `sql-runtime-limits-draft-result-03.json` | First SQL-length draft; error-code and parser-offset failures retained |
| `sql-runtime-limits-draft-result-04.json` | Boundary cases pass; peer schema-cache bypass still fails |
| `sql-runtime-limits-draft-result-05.json` | Ten original groups, 68 boundaries and 16 schema observations match |
| `sql-length-boundaries-before-03.json` | Final boundary baseline and pinned reference observations |
| `sql-length-schema-before-02.json` | Saved-schema baseline, including repeated refusal and constant queries after failure |
| `sql-length-reprepare-before-01.json` | Two whitespace-related reprepare failures and two passing controls |
| `sql-runtime-limits-checkpoint-02.json` | Frozen fifth-draft tree and complete patch; provider changes archived separately |
| `sql-limits-mainline-02.json` | Latest fetch; `ad12db5ee` remains an ancestor |
| `sql-limits-frontend-result-01.json` | Fifth-draft core, logical models, BLOB, raw-text and binding regressions |
| `sql-limits-native-capi-result-01.json` | First native run; retains the Masstree catalog-initialization failure |
| `sql-limits-masstree-setup-failure-01.json` | Archived failed history and saved transaction identity |
| `sql-limits-masstree-setup-recovery-02.json` | Commit resolves twice on the copied history; original unchanged |
| `sql-limits-masstree-trigger-recheck-01.json` | One unchanged trigger comparison passes; timeout remains open |
| `sql-length-reprepare-before-02.json` | Reprepare baseline expanded to check the exact saved SQL |
| `sql-runtime-limits-draft-result-06.json` | Whitespace fix preserves the previous 237 observations; public-header compilation failure retained |
| `sql-length-reprepare-header-result-01.json` | Corrected candidate header, 20 matching reprepare observations, parser/PG checks and strict binding Clippy |
| `sql-limits-core-clippy-audit-02.json` | Sixth draft adds no diagnostics to the 105-message core baseline |
| `sql-limits-native-capi-result-02.json` | Both engines pass all 22 selected checks and 263 observations per engine |
| `sql-limits-corpus-result-01.json` | Full frontend corpus: 24,208 passed, 873 existing skips |
| `sql-length-reprepare-public-header-result-01.json` | Exact candidate header adopted; real public-header consumer compiles and all 20 observations pass |
| `sql-runtime-limits-checkpoint-03.json` | SQL-length complete patch, source tree and provider changes with exact qualification identities |
| `sql-limits-mainline-03.json` | Checkpoint fetch; mainline remains an ancestor |
| `sql-expression-limits-before-01.json` | 630 expression, query and schema observations against the pre-expression draft |
| `sql-expression-limits-before-02.json` | Expanded 1,118-observation baseline, including unused CTEs and deterministic singleton IN |
| `sql-runtime-limits-draft-result-07.json` | First expression implementation; ordinary expressions pass, query/schema gaps retained |
| `sql-expression-limits-checkpoint-01.json` | Complete first-expression patch and source tree |
| `sql-expression-limits-before-03.json` | Adds used/recursive CTEs and cached scalar views, retaining first-draft failures |
| `sql-runtime-limits-draft-result-08.json` | Original expression/query sets pass; schema failures retained; parser, PG and binding Clippy pass |
| `sql-expression-limits-draft-02.json` | Extended second draft: 1,159 matching observations and eleven mismatches |
| `sql-expression-default-depth-01.json` | Default scalar-subquery boundary matches through depth 99; stack-guard differences retained |
| `sql-expression-view-depth-before-01.json` | Cold and primed scalar views retain the same low-limit mismatch |
| `sql-limits-core-clippy-audit-03.json` | Expression draft adds no diagnostics to the 105-message core baseline |
| `sql-limits-native-capi-result-03.json` | Both engines pass all 25 selected checks and 791 observations per engine |
| `sql-limits-frontend-result-02.json` | Core/models/AST-parser Clippy pass; retains the 15-pass/1-fail stack suite |
| `sql-limits-corpus-result-02.json` | Expression draft passes the full frontend corpus: 24,208 cases, 873 existing skips |
| `sql-expression-default-depth-before-01.json` | Pre-expression draft incorrectly accepts scalar nesting levels 44, 98 and 99 |
| `sql-limits-stack-expectation-result-01.json` | Corrected stack-boundary expectation and new scalar-limit regression both pass |
| `sql-runtime-limits-checkpoint-04.json` | Current complete patch, provider files and evidence hashes; records the test-only source delta |
| `sql-limits-mainline-04.json` | Mainline fetch still finds `ad12db5ee` already included |
