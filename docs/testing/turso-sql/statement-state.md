# Statement completion and interrupt state

Patch 0157 adds `sqlite3_complete16` and `sqlite3_is_interrupted`. Replaying
the series produced tree `f362ccba1bd851da947150ac3ce566e9a8e7b406`
from frontend commit `53f29e8d5baf9bab0fbb2a0cd59088dd77720b3b`.

## Behavior checked against SQLite 3.50.4

* `complete16` feeds the existing statement scanner after converting
  NUL-terminated input. Four modes cover native order, either byte order
  mark and unaligned input. Each checks 20 strings with comments, quoted
  text, trigger bodies, embedded NULs and supplementary characters.
  An injected allocation failure returns `SQLITE_NOMEM` and retry succeeds.
* `interrupt-state` checks 36 observations across three histories. An idle
  interrupt sets the public flag. The next prepare or execution with no
  active statements clears it. Two active cursors both report interruption.
  Finalizing or resetting a cursor leaves the flag visible.
* `interrupt-thread` checks that another thread can read the flag before
  and after interrupting a statement blocked in a callback. The callback
  returns, step and finalize report `SQLITE_INTERRUPT`, and the process exits.

The [run manifest](statement-state-logs.sha256) retains both initial missing
symbol link errors. With the patch, the KV model passed 39 cases with 484
matching observations. Each native engine passed 11 cases with 177 matching
observations, including three trace callback cases. All 153 SQL components,
four selected frontend tests, strict binding and owned Clippy checks and
C11/C++17 declaration checks passed. The fixture lists agree on 1,072 modes.

Use [build_capi_fixtures.py](../../../scripts/sql/build_capi_fixtures.py)
with `--suite complete16 --suite interrupt-state --suite interrupt-thread
--suite trace-interrupt`. For a native build, pass the manifest and controller
to [run_capi_fixtures.py](../../../scripts/sql/run_capi_fixtures.py).
The model selection also includes `trace-alter-interrupt`, both UTF-16
prepare suites and both [function registration suites](function-registration.md).

These cases cover explicit interrupt requests. Interruption during parsing,
progress-handler cancellation and interactions with checkpoints need
separate comparison. The [inventory](c-api-symbols.md) tracks missing APIs.
