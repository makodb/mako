# Constraint error codes in the Rust API and CLI

Mako's SQLite dialect now preserves Turso's typed constraint errors after SQL
execution and undo. The previous formatter converted most constraint kinds to
the general `Constraint` variant, losing the extended code. A primary-key
negative control returned 19 instead of 1555; the earlier multi-owner UNIQUE
history returned 19 instead of 2067. Both failed histories remain preserved.

The private dialect forwards SQLite parsing, internal schema parsing and
parameter-marker handling to the pinned `SqliteDialect`. It changes error
formatting only. Constraint errors retain `ConstraintViolation` with their
original kind and message, so `sqlite_extended_result_code()` can report the
subtype. Conflict handling, statement undo and distributed commit use the same
execution path. The CLI's existing JSON error field now carries those codes.

The new Rust test covers PRIMARY KEY, UNIQUE, NOT NULL, CHECK, trigger RAISE,
STRICT datatype and immediate foreign-key failures through batch execution,
prepared stepping and row callbacks. All 21 histories check primary code,
extended code, exact message and preservation of earlier transaction work.
A deferred foreign-key history checks failed COMMIT, transaction repair and
successful completion. The CLI history checks all seven classes, its JSON
codes and messages, rollback of the failed batch, and durable reopen.
The multi-owner UNIQUE test again requires extended code 2067 while checking
statement rollback across table and index owners.

The rebuilt SQLite 3.50.4 oracle passes 15 histories for the same constraint
classes and deferred repair. Its prepared cases additionally record SQLite C
reset reporting the preceding step error. Turso's Rust reset clears execution
state and currently has a different return contract. This checkpoint qualifies
the selected Rust/CLI errors; it does not qualify SQLite C reset or C bindings.

Each engine passes all 103 native SQL tests, six differential cases, five
replica target cases and five multi-owner target cases, with child-process
entry points included in the last two counts. The two new native tests also
pass with test hooks disabled. Each CLI gate passes one unit case, 14 hook
process cases and 13 production process cases. Strict SQL/CLI Clippy and the
production dependency checks pass. CI includes the new C oracle.

The frozen implementation tree is `0cbbf73b64041b582e4fced03273c4aeb15bcf8e` over `af86dca7eb7c486e4cd01a4f1bd9f11b3f6d26d7`.
The unchanged 19-patch Turso tree is
`031524f8981e909bab945e17e7641671f697f5a8` over upstream
`a574b02af3fd637a620b62525c6b62250c887654`. Final source hashes match the
qualification inputs. The [artifact manifest](constraint-codes-logs.sha256)
preserves commands, source copies, passing results and the failed fixture under
`/var/tmp/mako-turso-sql-build`.

Shared KV, runtime, physical engines, wire/journal formats and pinned Turso
source are unchanged. The preceding core/model/corpus, upper and sanitizer
results were not repeated for this binding change. Other error-code classes,
the C API and complete statement reset/finalize compatibility remain open.
The next recovery work is a coordinator crash after durable Commit with one
participant installed and another prepared, followed by migration restart and
active cursor failure histories. Full SQLite compatibility is still incomplete.
