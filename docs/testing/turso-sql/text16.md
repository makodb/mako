# UTF-16 inputs with signed lengths

Patch 0123 adds `sqlite3_bind_text16`, `sqlite3_result_text16`,
`sqlite3_result_text16le` and `sqlite3_result_text16be`. The maintained
123-patch series reconstructs `aa1036249a0b68b301f0ae9654fb4fdc9c558b56`
and exactly matches the qualified source.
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
`sql-text16-edit-03.json`. It passes all 16,674 C observations across 129 cases,
including retained text64 allocation, reentry and ownership controls, six core
inspection tests, 18 binding tests and strict binding lint. Source hashes remain
unchanged. Four typed C/C++ header consumers and 192 sanitizer-enabled fixture
runs pass, matching 16,491 observations per implementation. The database
libraries are uninstrumented; the memory-failure controls retain their separate
384 MiB limit. Three additional maintained fixtures match SQLite release and
debug builds on 180 allocation-failure, 280 destructor-reentry and 224 storage
observations per implementation. The storage cases cover ordinary tables,
indexes, schema changes, rollback and reopen. The bounded reentry and storage
cases also pass 96 additional sanitizer-enabled runs, with 504 observations per
implementation. Production Rust source is unchanged from the standalone run.

The isolated provider `/build/mako-sql-text16-draft` includes those bounded
fixtures and two full runtime restart tests. Both engines pass
90 selected native cases each: 87 C modes with 929 observations, the two restart
policies and fixture-manifest coverage. Strict owned lint passes on both engines.
The terminal audit verifies all 180 cases, captured C observations, source maps,
archives, binaries and logs. The integration preflight replays all 123 patches
from the pinned upstream revision; the landing record verifies the managed
checkout and all provider files. The C inventory now declares and exports
134 functions on each engine, with 144 reference functions and three globals
still missing. Seven aborting stubs and 41 declaration differences remain.

The [manifest](text16-logs.sha256) preserves the probe records, isolated source
identities and an initial driver syntax error that occurred before execution.
Full SQLite compatibility and all earlier corpus and recovery failures remain
open.
