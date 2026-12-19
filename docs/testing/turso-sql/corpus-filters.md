# Sharing fixtures across SQL regression cases

Patch 0163 adds repeatable name filters to Turso's SQL test runner. Use
one invocation for cases that load the same fixture. For example, from
`build_sql/turso/sqlite/conformance` with the model runner on PATH and
`MAKO_SQL_CORPUS_DEFAULTS` set to the generated seed 42 fixtures, run

```sh
mako_sqltest run sqlite-sqltests/join/default.sqltest \
    sqlite-sqltests/where/default.sqltest --backend mako-model --jobs 1 \
    --snapshot-mode no --snapshot-filter __never__ \
    -f 'innerjoin-leftjoin-*' -f innerjoin-leftjoin-where \
    -f where-random-checks-right-join-unmatched-rows
```

The runner matches any supplied pattern. Overlap does not reschedule a
case. Each configured database still runs independently. The snapshot
selector also applies to snapshots. Callers constructing Rust runner
configurations directly now use `filters: Vec<String>`. The builder
`with_filter` appends one pattern per call.

## Model measurements

Both invocations of the original runner and the combined run passed the
same six cases across the two rowid configurations. Separate invocations
took 50.70 and 52.24 seconds and created four fixture templates. One
invocation took 73.81 seconds and created two templates and six independent
database journals. This is one wall-clock comparison on a shared machine.
The template count directly measures the avoided imports.

The old CLI rejected repeated filters with exit 2. The first new unit test
failed to compile because it read a name from the file result. After
iterating the contained test results, all 314 runner library tests passed.
A staged build of the Mako model runner selected two savepoint cases with
three filters, one repeated. The installed patch series verified at tree
`abebe8fb0b9d388e1e59de255d3e1c51947a4f74`.

## Corpus follow-up before the runner change

The selection covers eleven occurrences from the historical failure and
error list and four controls. SQL text, fixtures, expected rows and the
90-second query deadline were unchanged.

| Selection | Shared KV model | Masstree | RocksDB |
| --- | --- | --- | --- |
| Overflow savepoint rollback | 4 passed | 4 passed | 4 passed |
| Foreign key deferral with checkpoint | Unsupported checkpoint | 1 passed | 1 passed |
| Synchronous pragma functions | 4 passed | 4 passed | 4 passed |
| Two left joins, rowid alias | 2 passed | 2 passed | 2 passed |
| Same joins without alias | 2 passed | 1 query timeout, 1 incomplete | 2 incomplete |
| Unmatched right join, both configurations | 2 passed | Unrun | Unrun |

Both native probes hit the separate 480-second subprocess deadline while
running the join file. The Masstree journal recorded a 90-second query
timeout before that stop. The original foreign key test requires a real
checkpoint. The model correctly reported that operation as unsupported.

The [artifact hashes](corpus-filters-logs.sha256) cover the command
records, logs, query journals, fixtures and preserved runners. The staged
build compared the SQL workspace copy and the frontend diff before and
after compilation. These are focused results. The historical discovery
totals remain unchanged.
