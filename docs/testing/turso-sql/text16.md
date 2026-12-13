# UTF-16 inputs with signed lengths

An isolated draft adds `sqlite3_bind_text16`, `sqlite3_result_text16`,
`sqlite3_result_text16le` and `sqlite3_result_text16be`. It is not integrated.
The wrappers share the text64 conversion, BOM and ownership handling. Binding
preserves signed negative lengths through the existing text64 scanner. Results
scan for aligned UTF-16 terminators within the connection byte limit before
passing an explicit length to text64.

SQLite 3.50.4 release and debug builds agree on 3,832 observations for sizes,
negative lengths, statement state, ownership, NULL inputs and result replacement.
Another 632 observations cover Unicode, BOMs, embedded NULs and odd lengths.
A protected-page fixture matches 49 observations for scanning at odd and even
byte limits. A temporary C dispatch shim over the captured text64 library
matches all 4,513 observations. This supports the dispatch design; it does not
qualify the Rust implementation. Malformed Unicode results characterize the
pinned reference only.

The Rust draft is `/build/turso-text16-draft`, recorded in
`sql-text16-edit-02.json`. It passes all 16,674 C observations across 129 cases,
including retained text64 allocation, reentry and ownership controls, six core
inspection tests, 18 binding tests and strict binding lint. Source hashes remain
unchanged. Four typed C/C++ header consumers and 192 sanitizer-enabled fixture
runs pass, matching 16,491 observations per implementation. The database
libraries are uninstrumented; the memory-failure controls retain their separate
384 MiB limit. Native Mako validation remains required. The integrated inventory
still has 130 functions.

The [manifest](text16-logs.sha256) preserves the probe records, isolated source
identities and an initial driver syntax error that occurred before execution.
Full SQLite compatibility and all earlier corpus and recovery failures remain
open.
