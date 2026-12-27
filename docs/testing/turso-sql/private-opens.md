# Private and URI database opens

Patch 0149 adds SQLite open-name decoding and private handles to the external
storage C binding. The Mako provider resolves persistent names against its
registry after URI decoding. Unknown names never create a local persistent file.
Private memory and temporary opens also work before any Mako registration.

The parser validates initial access flags, decodes URI path and option bytes,
handles local authorities and fragments, and applies mode and cache options in
order. Invalid modes return ERROR; permission escalation returns PERM. URI
`mode=memory` clears the original access bits as SQLite does. Direct read-only
`:memory:` and temporary opens remain read-only for main while allowing TEMP
writes. Each connection has its own restriction even when a named memory
instance is shared with writable handles.

An empty filename owns a temporary file reserved with create_new. Both
sqlite3_db_filename and PRAGMA database_list report an empty filename.
close_v2 retains the file through outstanding statements; finalization removes
the file and sidecars. URI memory instances share by decoded name only when
shared cache is selected, and disappear after their final owner closes.
At this checkpoint private connections could attach private memory databases.
Patch 0153 added [registered attachments](private-attachments.md). Patch 0154
added [URI handling](private-attachments.md#uri-access-modes).

Six C API tests cover private isolation and access modes, registration-free
opens, URI catalog lookup and error diagnostics, named-memory and zombie-handle
lifetimes, temporary-file metadata and removal, the persistent attachment
boundary, and Mako/private backup round trips. The original four tests failed
before implementation. Additional regressions found the exposed temporary path
and native ATTACH bypass; both failed before their corrections and now pass.
Twenty-six pinned SQLite reference scenarios record access, URI and sharing
behavior, including a shared-cache locking expectation that remains open here.

The final component command passes 126 SQL/C API tests and strict owned
SQL/C API/KV lint. It also passes the frontend provider ownership test from
Turso's workspace, taking 118.50 seconds overall including its separate build.
The registration-free test passed by itself in a fresh process. Two fresh Mako
RocksDB C API histories pass in 124.01 seconds including compilation. They cover
URI mode enforcement and Mako-to-memory-to-Mako backup followed by opening a
new Mako handle. They do not establish crash recovery. Final source guards
match the current inputs.

The retained failures include the initial missing-open behavior, two missing
constructor fields, the temporary filename assertion, the native attachment
assertion and a Cargo invocation that tried to test a dependency from the wrong
workspace. The corrected command uses Turso's workspace for its provider test.
Failed native-file fixtures remain in the build container. No failed Mako
runtime history was created by this batch.

The 149-patch series reconstructs commit
`5539be5322a17c2ff9e1feb904c49489846ae711`, tree
`f8c79f5f51159a669212124be2c6f4ffdaa3ca3f`. Mainline was fetched and is already
included at `5f36c3724663a60540a3df29ffc55f6249da082b`.

Native shared-cache table locking, journal-mode parity, URI options interpreted
by a VFS, custom VFS selection and allocation failures remain open. The
[deserialization checkpoint](deserialization.md) covers connection-local images
and buffer ownership.
