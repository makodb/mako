# Compound order elision

Status: standalone and focused native checks pass on both Mako engines;
combined regression checks and integration remain open.

The native C projection fixtures fail on both engines for this query:

```sql
SELECT 1
FROM (
    SELECT f(x) AS a, x AS b FROM t
    UNION ALL
    SELECT f(x), x FROM t
    ORDER BY a
)
ORDER BY 1;
```

SQLite omits the inner order and never calls `f`. The integrated frontend
calls it six times for the fixture's three-row table. If `f` returns an error,
the query fails instead of returning six rows. Both the integrated parent
and checkpoint build12 reproduce the failure. The four native histories,
their binaries, and the reference comparison are retained in
`sql-checkpoint-native-projection-failure-01.json` through `-04.json` and
`sql-projection-regression-diagnostic-01.json`.

Merge planning copies a compound SELECT's ordering into its individual arms.
The existing optimization removes a redundant compound order, but leaves
those copies in place. They keep unused result expressions and scheduled
scalar subqueries alive. The isolated correction clears the copied arm
orders and their depth metadata, then removes unused scalar subquery work.
The existing guards still retain orders required by LIMIT, OFFSET,
materialization, window input, or set operations that compare complete rows.

The draft is `/build/turso-compound-order-draft`, based on frontend commit
`8f233f15a316f3c356fe762394adbc07881d08d2`. Its new
`compound-order-elision.sqltest` has fourteen cases whose expectations match
both pinned SQLite builds. Before the correction, seven fail and seven
boundary controls pass. Afterward, all fourteen pass.

The corrected frontend also passes all 610 unchanged C projection
observations and the complete native Turso SQL run, with 24,478 passes and
873 skips. Core tests pass 1,882 cases with nine existing ignores. Eighteen
C binding tests and 271 logical-model and statement-lifecycle tests pass.
Strict binding lint and PostgreSQL compilation pass. Core lint retains its
104 baseline diagnostics, with none added or removed.

`sql-compound-order-stage-02.json` preserves the three-file patch and these
records. It applies cleanly to the managed frontend, checkpoint draft and
logical rollback draft. The first focused driver incorrectly expected seven
C fixture groups instead of six; its successful build and setup failure are
preserved. The first staging check then found a trailing blank line in the
new SQL fixture. Removing that one newline leaves production unchanged, and
all fourteen SQL cases pass again. Neither setup issue changes test expectations.

The combined checkpoint, rollback and ordering candidate now passes all six
original C projection groups on both Mako engines, including the two groups
that failed before. Each engine matches all 610 observations.
`sql-combined-native-focused-02.json` and its separate audit retain those
results, fresh production libraries and executables. The broader run reuses
these exact binaries and results while testing the remaining native cases.
Combined standalone and native regression gates must finish before integration.
