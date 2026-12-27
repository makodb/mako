# ANALYZE statistics over logical storage

The full RocksDB corpus stopped after 822 passes at
`stat1-non-text-unmatched-tbl-rows-do-not-discard-other-stats`. The planner chose
index `ia` instead of the expected `ib`. The statistics loader required an
initialized native pager, so it skipped `sqlite_stat1` on Mako's logical backend.

Patch 0076 limits that pager check to native storage. Logical statistics use the
existing SQL cursor path. Two new model tests failed before the change and pass
after it. Each checks six stored-value forms on either the current connection or
a reopened SQL frontend. All 181 logical-storage tests pass.

Both Mako engines pass two fresh-process histories for current and reopened
frontends, all seven unchanged cases in `analyze-stat1-non-text-rows.sqltest`, and
strict adapter Clippy. Native histories also verify the selected rows and stored
statistics. The original 90-second SQL deadlines and expectations are unchanged.

The compiled frontend tree is `6409b3a7a2fbf3d07e4c42fb57a1ce356fac4e47`. The final tree is
`381e7c92454f866a4f7089676a81dbbb9b412c19`; the only later frontend change documents ANALYZE behavior. Production
code and tests retain the qualified hashes. The native corpus executables are
archived with hashes for the next full run.

Evidence under `/build/logs`:

- `sql-full-mako-discovery-03.json`: original failure and native history hashes.
- `sql-logical-stats-inputs-01.json` and `sql-logical-stats-result-01.json`: two
  failing regressions, the fix, and the passing 181-case model suite.
- `sql-logical-stats-native-inputs-01.json` and
  `sql-logical-stats-native-result-01.json`: both engine builds, native histories,
  original SQL selection, Clippy and artifact hashes.
- `sql-logical-stats-mainline-01.json`: mainline synchronization at this checkpoint.

This closes the missing statistics-load failure. Statistics refresh during
explicit writes and failures during the added internal read need further
coverage. The complete Mako SQL corpus, C API integration, sanitizer work and
the previously recorded participant-completion timeout investigations remain open.
