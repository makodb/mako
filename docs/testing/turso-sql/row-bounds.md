# Row-column bounds

Turso patch 17 checks a column index before pointer arithmetic. The typed
`Row::get` returns `InvalidArgument` for an index outside the result row.
`Row::get_value` panics before reading memory. Valid columns and type conversion
keep their existing behavior. Mako exposes these core row APIs directly.

Three regression tests fail against patch 16. They place an extra valid register
outside the result row, so the old getter returns the wrong value without the
test reading outside its allocation. The fixed tests also cover empty rows and
indices up to `usize::MAX`. A native history confirms that rejected indices do
not advance or damage a statement and that both subsequent rows remain usable.

All 1,874 frontend core tests pass, with nine existing ignored tests. All 68
logical model cases pass. Each engine passes four focused native histories for
row bounds, ordinary tables, catalog reprepare and private schema changes held
by a journal query. Strict SQL Clippy passes on both engines. Formatting, source
identity and patch replay checks pass.

Qualification uses implementation tree
`7dd95aa8e17c3201a5ae0b4edfc6c20a74318b56` over `6ea128141`, with Turso tree
`5f47ebea99ce881458d969cfaf535245b60d621c`. The
[artifact manifest](row-bounds-logs.sha256) records 16 files under
`/var/tmp/mako-turso-sql-build`.

This change only affects Rust row access. The complete SQL, differential, CLI
and native frontend corpus results remain recorded in the preceding
[journal-query checkpoint](journal-query.md); those full suites were not
repeated here. Runtime, shared KV, logical storage and physical engine code are
unchanged. Runtime policy switching and the remaining SQLite compatibility and
recovery work remain open.
