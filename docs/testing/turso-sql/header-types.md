# Public C declarations

Patch 0170 changes only the Turso C header. Its commit is
`422adfeccff51634979806132347b9be3d08a492` and its patched tree is
`7566bfd75dd4dcbcffa0467298a38674a627f93c`.

The pinned SQLite 3.50.4 header uses `long long` for `sqlite3_int64`.
On the tested Linux target `int64_t` is `long`. Both are 64 bits, but
pointers to the two types and function signatures that use them are
distinct. Applications passing a size pointer to `sqlite3_serialize`
should use `sqlite3_int64`. Code that used the earlier Mako header may
need to change the local variable's type.

The header also uses the SQLite opaque types for function contexts and
values, preserves the const input to `sqlite3_value_dup` and types the
destructors and window callbacks. The [inventory](c-api-symbols.md)
previously reported 36 differences after expanding typedefs. All 164
shared function declarations now match on this target. The native
libraries used for the export inventory are the preserved patch 0169
builds. This check verifies the public C declarations and symbol names.
It cannot establish the behavior of each implementation.

## Verification

The strict C consumer failed on the old header. The amended C11 and
C++17 checks in `scripts/sql/check_capi_utilities.py` check function
pointer assignments against both headers. The utility suite exercises
nine allocation cases, seven sleep cases and a database image round trip
with each header and the SQLite and Mako libraries.

Four of 148 C fixture suites initially failed to compile against the
draft due to missing extended result constants. The final header
declares all 77 extended codes, with values checked against the pinned
header. Two of the 34 Mako C consumer files also needed
`SQLITE_DIRECTONLY` and `SQLITE_INNOCUOUS` for window and aggregate
registration. The final compile checks pass for all those sources.
These are compile checks, separate from the runtime comparisons.

The [manifest](header-types-logs.sha256) records failed probes, the
candidate headers, inventories and utility results. The public API
still lacks 114 functions and three globals exported by the reference
library.
