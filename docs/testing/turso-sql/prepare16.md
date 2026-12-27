# UTF-16 statement preparation

Patch 0134 adds `sqlite3_prepare16_v2` and `sqlite3_prepare16_v3`. Both use the
existing UTF-8 preparation path after converting native-endian UTF-16 input.
A BOM selects the input byte order. The result retains automatic schema
reprepare and owns its SQL after the caller releases the original buffer.

The C comparison checks both APIs with native input, native and opposite-endian
BOMs, and unaligned buffers. It covers supplementary characters, comments,
quoted identifiers, multiple statements, embedded terminators, explicit and odd
byte bounds, empty input, syntax errors, converted SQL length limits, parameters,
schema reprepare and callback reentry. Tail pointers match the pinned SQLite
build's character-count rules, including its BOM behavior.

Eight further cases place input against an inaccessible memory page. Terminated,
bounded, odd-bound and zero-length preparations complete without reading that
page. All sixteen standalone comparisons match SQLite across 192 observations.
The allocation test rejects the conversion buffer for both APIs and verifies
`SQLITE_NOMEM`, a null statement, an unchanged tail, no published statement and a
successful retry. Existing binding unit tests and strict owned-code lint pass.

The same sixteen comparisons also pass through the production Mako SQL adapter
over `MemoryBackend`, matching all 192 observations in 0.49 seconds of model
execution. The warm model-library build took 13.17 seconds. C11 and C++17
consumers accept both declarations, and the symbol inventory finds both APIs in
the standalone and model libraries. It still reports 138 missing reference
functions, three missing globals, seven panicking stubs and forty declaration
differences. Those counts do not establish behavior for the remaining exports.
No storage contract changed in this patch, so this checkpoint uses the model
without launching a new native campaign.

The first fixture compile omitted `<stddef.h>`. After that correction, the
unchanged model library failed to link because both APIs were absent. The
integration script also counted comments as patches after applying the qualified
patch; the corrected count and full reconstruction verify the installed tree.
These setup failures remain recorded and do not count as qualification.

Full SQLite compatibility remains incomplete. The legacy `sqlite3_prepare16`
entry point is still absent. A retained malformed-input probe also demonstrates
an existing UTF-8 parser restriction reached through the new API: a lone
surrogate in a comment after `SELECT 1;` converts into non-UTF-8 bytes. SQLite
prepares the first statement, whereas Turso returns `SQLITE_MISUSE` while
validating the complete input. This requires lossless SQL input handling at the
parser boundary; the passing selection uses well-formed UTF-16.

## Database encoding follow-up

UTF-16 SQL input does not implement UTF-16 database encoding. The pinned oracle
confirms that UTF-16 databases change text-to-BLOB casts, `hex`, `octet_length`,
BLOB-to-text interpretation and attachment encoding. For `é中😀`, the UTF-8
byte length is nine and the UTF-16 byte length is eight. A created database
ignores attempts to change its encoding. SQLite documents the encoding and
attachment rules in its [encoding pragma](https://www.sqlite.org/pragma.html#pragma_encoding).

The remaining implementation must cover connection defaults and materialization,
transactional metadata and reopen, record encoding and malformed text retention,
scalar conversions and byte counts, BINARY ordering, custom collation preference
and factory requests, and matching encodings across TEMP and attached catalogs.
The current frontend hardcodes UTF-8 in schema creation and collation selection;
the Mako schema reader rejects other encoding cookies. Changing only the pragma
would leave these operations inconsistent.

Use the production adapter over `MemoryBackend` for these SQL comparisons.
Run focused native checks when the persisted format or transaction contract
changes, then batch broader recovery qualification.

See the [evidence hashes](prepare16-logs.sha256) and the
[development plan](../../plans/turso-sql.md#current-work).
