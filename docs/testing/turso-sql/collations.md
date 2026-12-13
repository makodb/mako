# Custom collation compatibility

The captured callback candidate does not yet implement SQLite's collation
registration contract. These comparisons use the immutable library from
`sql-writer-callback-after-01.json`, plus pinned SQLite 3.50.4 release and debug
libraries. No collation production change is included.

SQLite selects among collation implementations by text encoding. Registration
also controls when the old callback's destructor runs. Failed registration does
not transfer ownership to SQLite. The contract is documented in
[SQLite's collation registration reference](https://sqlite.org/c3ref/create_collation.html).
Its separate [collation-needed callback](https://sqlite.org/c3ref/collation_needed.html)
allows an application to register a missing collation during preparation.

## Captured results

| Comparison | SQLite release and debug | Candidate |
|---|---|---|
| Initial encoding matrix | 36 cases agree | All 36 abort during `PRAGMA encoding` setup |
| Default UTF-8 database, 12 encoding flags | 36 observations agree per library | Two cases match; ten differ |
| Replacement/deletion with no prepared statement | Both cases agree | Both match |
| Replacement/deletion with an idle prepared statement | Old destructor runs during registration | Destructor waits until the old program is discarded |
| Replacement/deletion with an active statement | Both return `SQLITE_BUSY` | Both return `SQLITE_OK` |

The first matrix's setup failures are not evidence about callback encoding.
The follow-up removes that PRAGMA setup and reaches registration for every flag.
UTF-8 flags `1` and `257` match the reference. The candidate incorrectly accepts
the six invalid flags tested. It also passes UTF-8 bytes to callbacks registered
with UTF-16LE, UTF-16BE, native UTF-16 and aligned native UTF-16. The fixture checks
callback byte lengths, embedded NULs, alignment, registration errors and ownership.
Its text samples are ASCII; broader Unicode conversion tests remain required.

The lifecycle comparison has six cases and eighteen observations per library.
Both cases without a prepared statement match. Four cases with prepared or
active statements differ. The candidate also leaves the prior `SQLITE_ROW`
diagnostic visible after accepting replacement of an active collation.

## Evidence and next work

`sql-collation-contract-before-01.json` retains the original 42-case comparison,
including the 36 setup assertions. `sql-collation-encoding-before-02.json` records
the separate twelve-case follow-up. `sql-collation-contract-audit-01.json` verifies
the fixture, library, executable and output hashes, reference agreement and every
recorded mismatch. The audit succeeds at checking evidence and explicitly
records compatibility failure. The [manifest](collations-logs.sha256) records
these immutable records.

Implementation must preserve distinct registrations by encoding, convert callback
arguments with allocation-error propagation, reject replacement while a statement
is active, and release old application contexts at SQLite's registration boundary.
Callback reentry must not run while the binding's diagnostic mutex is held.
The plain and UTF-16 registration APIs and both collation-needed APIs are also
missing. Tests must cover indexes, schema reload, prepared-statement invalidation,
multiple encodings, Unicode, callback reentry and connection teardown. Native
qualification on both Mako engines follows the standalone comparison.

The current core comparator returns an infallible ordering. UTF-16 conversion
therefore needs an explicit error path before it can safely allocate callback
arguments. The current ownership model also retains callback contexts through
compiled programs. Both constraints need implementation work; accepting a flag
alone would not satisfy the contract.
