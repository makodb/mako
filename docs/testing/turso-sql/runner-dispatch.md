# SQL corpus task dispatch

Patch 0075 replaces eager task spawning with bounded dispatch. Its frontend
tree is `260cc9bbfc3312fe39d66c08610a268185d2e89d`, based on the qualified window
tree `8ed1d505880df60aab80229667f3494f227862bc`. Only the vendored SQL runner changes.

The old runner spawned every case, then limited execution with a semaphore.
On a current-thread Tokio runtime, a synchronous backend could finish many
queued cases before the result collector ran. With one job and fail-fast,
a three-case probe executed all three cases but reported only the first
failure. A 128-case probe executed 61 before reporting that failure. The CLI
already flushes each reported result; this delay came from task scheduling.

The runner now prepares futures without spawning them. It dispatches at most
the configured job count, reports a completion, checks for failure, and only
then dispatches a replacement. With one job, no later case starts after a
failure. With multiple jobs, already dispatched cases may have started; the
runner aborts and drains remaining tasks before returning. File runs and
loaded corpora share this behavior. Dropping the task set also cancels its
remaining tasks. Filtering, snapshots, matrix selection and SQL expectations
are unchanged.

## Validation

Four regressions check actual database creation counts, progress callbacks,
fail-fast for direct file runs, and concurrent asynchronous jobs under the
configured limit. Before the fix, three fail and the concurrency control
passes. After the fix, all 313 runner tests pass. Error creation and ordinary
comparison failures both stop dispatch. Formatting and patch checks pass.

Unrestricted Clippy first stops on a preexisting macro dependency warning.
With dependency linting disabled, the runner itself has preexisting
`collapsible_if` and `cmp_owned` diagnostics. Baseline and candidate diagnostics
match by lint, message, filename and source text. A final invocation denies
all warnings except those two proven unchanged lint classes. This is a
baseline-relative check, not a warning-free upstream source claim.

## Interrupted Mako discovery

The original full selection ran on RocksDB for about 41 minutes and reported
122 passes, zero failures, zero errors and zero skips before replacement.
SIGINT ended it with status 130. Its driver finished archiving logs and native
histories and verified that source inputs remained unchanged. Histories beyond
the reported results are not counted as passes. Unexecuted cases remain open.
No SQL expectation or capability filter was changed to accommodate the runner.

The next full-Mako run must use this dispatch fix. This checkpoint does not
qualify the full corpus, Masstree corpus coverage or SQLite compatibility.

## Evidence

Records are retained under `/build/logs` in the build container:

- `sql-runner-fail-fast-discovery-01.json`: exact original runner execution probe.
- `sql-runner-dispatch-baseline-01.json`: three failing regressions before the fix.
- `sql-runner-dispatch-qualified-01.json` and `-02.json`: passing tests and retained
  Clippy failures against upstream style warnings.
- `sql-runner-dispatch-qualified-03.json`: passing final checks and baseline
  diagnostic comparison for the unchanged candidate.
- `sql-full-mako-discovery-cancel-01.json`: reason, process identity and observed
  counts before interrupting the original discovery.
- `sql-full-mako-discovery-01.json`: final interrupted status, input hashes,
  binaries, logs and native histories.

The native window and transaction qualifications remain tied to their original
tree. The runner patch changes no production SQL, KV or runtime source.
