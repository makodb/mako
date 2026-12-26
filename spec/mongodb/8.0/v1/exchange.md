# Connecting and exchanging documents

[exchange.json](exchange.json) specifies the required V1 cases for these twelve
commands. Each entry gives a bounded promise, the principal
[rule IDs and their sources](../rules.json) and the complete names of the
[histories](../histories.sha256) to execute. All primary steps of a selected
history matter, including readback, monitored calls and checks of the fixture.
Shared histories can exercise more than one promise. A command name alone
does not imply support for every argument combination.

Use [the pinned sources](../origins.json) for MongoDB Community 8.0.38 and
libmongoc 2.6.1. The [executable inputs](../mongo80/histories.py) specify
the collection, initial rows, argument values and expected changes. Use a
fresh namespace or the fixture state specified there. Compare BSON values
and types, bind generated identities on first appearance and reuse those
bindings. Order comparisons require an explicit sort with unique keys or
another ordering guarantee. Ignore variation only where the predicate
permits it.

## Where the promises apply

| Profile | Required observations |
|---|---|
| `standalone` | Default for wire commands, reads, writes and C helper calls. Ordinary, unsharded collections. |
| `replica` | A single writable primary. Repeat the capacity, selected-endpoint and C cursor ownership checks here. |
| `secure` | Standalone with verified TLS on loopback. Check hello, authenticated identity and permissions on ordinary data. |
| `auth-standalone` | Fixture accounts and SCRAM counters isolate negotiation, rejected authentication and fresh connections. |

The register names the exact cases on each profile through the history
definitions. User and role creation, grants and revocations establish the
fixture. A protected `dbStats` reads a seeded database to make successful
authentication observable. These auxiliary calls carry checks but confer
no general administration or statistics API support. The same distinction
applies to index setup, validation setup and counts used as independent
storage observations.

## Handshake and identity

- **`hello`.** A writable standalone or primary advertises
  `isWritablePrimary`, `maxWireVersion` 25, `maxBsonObjectSize` 16777216,
  `maxMessageSizeBytes` 48000000 and `maxWriteBatchSize` 100000.
  Repeat on the same connection. Check `setName` on the primary.
  The initial OP_QUERY compatibility path accepts `hello`, `isMaster`
  and `ismaster` on `admin.$cmd` with either `secondaryOk` setting.
  Correlate its one OP_REPLY document and closed cursor, then switch to
  OP_MSG. Check `helloOk` negotiation for the legacy spellings. Accept the
  legacy `ismaster` role field on that path. Other commands use the
  canonical spelling in the register.
- **Client metadata.** Fresh `client` documents require driver name and
  version and OS type strings. Extra fields may appear. Missing mandatory
  strings fail with 183, wrong string types with TypeMismatch. Count UTF-8
  bytes of `application.name` up to 128 and BSON bytes of `client` up to
  512. Check both sides of each bound.
- **`ping`.** A responsive server acknowledges the no-op. OP_MSG uses
  little-endian length and opcode 2013, a correlated `responseTo`, known
  required flags and no `moreToCome` on single replies. Require one
  kind-0 body with unique top-level names and a request `$db`. Exercise a
  high optional flag and a valid trailing CRC-32C. Ordinary C calls omit
  API declarations. For a configured ping, send `apiVersion` equal to
  `"1"` and just the explicitly selected `apiStrict` and
  `apiDeprecationErrors` booleans, including false.
- **`buildInfo`.** Check compatible string and numeric 8.0 versions, build
  metadata, storage engines and BSON ceiling. Individual build identifiers
  can vary.
- **`connectionStatus`.** On an unauthenticated connection require empty
  `authenticatedUsers` and `authenticatedUserRoles`. Return
  `authenticatedUserPrivileges` only with `showPrivileges` true. Reject
  binary in that field. On authenticated connections compare exact user,
  source database, granted roles and collection actions for each account.

C checks use `mongoc_client_new_from_uri_with_error`,
`mongoc_client_set_server_api`, `mongoc_client_select_server`,
`mongoc_client_get_server_descriptions`, `mongoc_client_get_server_description`
and `mongoc_client_get_handshake_description`. Inspect the selected id,
host, role, timing, negotiated compressor and hello via the
`mongoc_server_description_*` accessors. Copies remain usable independently.
The simple command paths are `mongoc_client_command_simple`,
`mongoc_client_command_simple_with_server_id` and
`mongoc_database_command_simple`. The last uses primary by default and no
inherited read or write concerns. Match command monitoring events in order,
including the database, argument placement and redaction of sensitive user
setup commands.

### TLS and SCRAM

The trusted fixture CA and matching loopback name permit a TLS greeting
without a client certificate under the fixture's server policy. Use URI
credentials or the `mongoc_uri_set_username`, `mongoc_uri_set_password`,
`mongoc_uri_set_auth_source` and `mongoc_uri_set_auth_mechanism` paths.
Construction sends no application command.

With an explicit enabled SCRAM mechanism the client speculates that method
and skips mechanism discovery. With no choice, request `saslSupportedMechs`
for the qualified user once and speculate SCRAM-SHA-256. Complete SHA-256
when offered and SHA-1 on the SHA-1-only fixture. Check discovery,
speculation, one successful login and one protected read independently.
Each new connection in the reconnect cases authenticates afresh. An absent
identity or a method unavailable to that account gives a C authentication
error, no successful login and no protected command event.

After successful authentication apply the union of granted roles to the
exact collection. Missing insert or find permission gives Unauthorized (13),
false and a populated C error. An authorized read must still see the prior
data. These checks cover the externally visible conversation. They leave
individual SASL payload encodings and TLS failure permutations outside V1.

## BSON, reads and cursor lifetime

Keep the distinction between an omitted field, null, boolean, int32,
int64, double, Decimal128, string, document, array, date, timestamp,
ObjectId and binary. Test UTF-8 with embedded NUL, int64 above the exact
integer range of double, dates before the epoch, and all Decimal128
payload bytes including signed zero, scale and nonfinite examples.
Preserve binary subtypes 0 through 4 in the listed cases, including the
inner length of subtype 2 and distinct UUID tags. Check indexed and
unindexed binary predicates. A 16 MiB document permits a same-width edit.
Reject a one-byte expansion and verify stored size and value.

- **`find`.** Omitted `filter` selects all. Support field equality and
  `$eq`, `$ne`, `$gt`, `$gte`, `$lt`, `$lte`, `$in`, `$nin`, `$mod`,
  `$exists`, `$type`, `$and`, `$or`, `$nor`, `$not`, bounded `$regex`
  and `$options: "i"` in the supplied domains. A null equality matches
  missing, null and arrays containing null. `$ne` null is the complement.
  Observe document key order, array order, dotted paths, numeric offsets,
  `$size`, `$all` and the single-element requirement of `$elemMatch`.
  Use `let` constants in the selected `$expr` comparisons.
- **Selection and shape.** Check `sort`, then `skip` before `limit`.
  A zero limit is unbounded. Inclusion `projection` retains `_id` unless
  suppressed, omits missing fields and supports the selected positional
  `$`, `$elemMatch` and `$slice` forms. Check exclusion too. Reject an
  empty name, conflicting slice and member projections and mixed inclusion
  and exclusion outside `_id`. A `hint` can name a suitable index or
  specify its key. For an ascending scan, `min` is inclusive and `max`
  exclusive. Check absent bounds, missing index and unhinted secondary
  bounds. Both `allowDiskUse` values preserve the small result.
  `maxTimeMS` zero is unbounded. The C cursor propagates `comment`.
- **`getMore`.** A cursor reply carries `ns`, an int64 `id` and
  `firstBatch` or `nextBatch`. Keep `collection` and the live id together.
  In `cursor-lifetime`, `batchSize` zero opens an empty first batch over
  five rows. Sizes 2 and 8 then return two and three rows, closing with
  id zero. A first batch of one alone leaves a live id. With
  `singleBatch` true the same request closes immediately. A wrong
  nonempty collection fails with 13, an empty one with a command error.
  The original continuation must still return exactly the unseen rows.
- **`killCursors`.** On the owning namespace pass the live id in
  `cursors`, require its inclusion in `cursorsKilled` and assert a later
  `getMore` fails with CursorNotFound (43). Check that the documents
  remain. In `driver-runner_find_cursor` match started and succeeded
  events through a partial read, continuation and early destruction.

`mongoc_collection_find_with_opts` is lazy. The first `mongoc_cursor_next`
dispatches the query. Check `mongoc_cursor_current`, `mongoc_cursor_more`,
`mongoc_cursor_error` and `mongoc_cursor_get_id` separately from buffered
rows. The final id can be zero with unread rows. The first unsuccessful
advance on exhaustion has no error. Another advance sets a local error.
The limit setter acts before execution and the batch size setter can
resize subsequent pages. Check both getters, `mongoc_cursor_get_host`,
the server id getter and setter and `mongoc_cursor_clone`. A clone starts
at the beginning and leaves the original cursor alone.
`mongoc_cursor_destroy` releases a live cursor and avoids a redundant kill
after exhaustion. The findOne shape uses limit one and `singleBatch`.

## Writes, partial success and rejection

Use acknowledged writes unless testing a local refusal. An OP_MSG kind-1
sequence supplies a batch argument once, in sequence order. For the
selected typed fields in `read_type_*`, `write_type_*` and
`typed_write_*`, replace one argument by generic binary and compare a
well-typed control. A command rejection requires a positive code and
nonempty message, with no successful result cursor or item errors.
The simple C call must return false and expose the same server code under
error API version two. Check storage before the valid control and again
after it. Distinguish item errors under a successful command from local
C validation failures, which emit no started command.

| Command | Arguments, defaults and observable effects |
|---|---|
| `insert` | Supply `documents` inline or by sequence. Count successful writes in `n`. A duplicate `_id` gives code 11000 and a zero-based item index. Keep the prior document. With `ordered` absent or true retain the successful prefix and stop. False permits subsequent successes. Count all 100000 sequence entries even with a duplicate second item. Reject 100001 before any write. Include the selected `bypassDocumentValidation`, `comment` and `maxTimeMS` controls. |
| `update` | Each `updates` item has `q` and `u`. A default single operation selects at most one match. A statement `sort` chooses the first in order. Reject `sort` with `multi` true at command level with FailedToParse (9). `upsert` defaults false. When true, a miss can build from equality terms and modifications. Report index and inserted id. `n` counts matches and upserts, `nModified` counts changes to existing documents. Check replacement, modifier and pipeline encodings. |
| `delete` | Each `deletes` item has `q` and required integer `limit`. One deletes at most one row, zero all matches. Return the deleted count, including zero on a miss. Exercise -1, 2 and 0.5 with code 9, unchanged data and valid controls. |
| `findAndModify` | Check `query`, `sort`, `fields`, `update` or `remove`, `new`, `upsert`, `let`, `arrayFilters`, `hint`, `comment` and the validation bypass control. The default image is the prior document. Return the new image on request, null for a missing prior document, or the removed document on successful deletion. Project the returned image independently of storage. On a duplicate upsert require 11000 and key details. On strict validation failure require 121 and failing document details. Check unchanged rows after rejection. |
| `bulkWrite` | Address `admin`. Supply `ops` and `nsInfo` separately, with zero-based namespace indexes. Check ordered and unordered cases. The raw `errorsOnly` default includes successes. With true, return errors only. Check `cursor.batchSize` and continue on `admin.$cmd.bulkWrite`. Require original `idx`, affected counts and update modification counts, plus `nErrors`, `nInserted`, `nMatched`, `nModified`, `nUpserted` and `nDeleted`. A duplicate reports 11000 and key details at its original index. |

For update and delete use statement `hint`, command `let`, `comment`,
`maxTimeMS` zero and `ordered`. Check named and key-pattern hints.
A missing index produces a statement error without a write for that item.
Test a failed first item, a successful prefix, multiple independent errors
and an all-success control. Ordered execution is the default. For unordered
execution compare original indices and effects independently of error order.

### Modification forms

- Preserve the identifier of a matched replacement. For modifier updates
  check `$set`, `$unset`, `$inc`, `$mul`, `$min`, `$max`, `$rename`,
  `$bit` and `$setOnInsert`. Apply insert-only changes only on creation.
- For arrays check `$push` with `$each`, `$position`, `$sort` and
  `$slice`, plus `$pop`, `$pull`, `$pullAll` and `$addToSet`. Positional
  `$` selects the first match, `$[]` every element and `$[name]` the
  elements matching `arrayFilters`, including nested array paths. Count
  each changed document once. Missing named bindings give BadValue (2) as
  an item error on update and bulkWrite or a command error on
  findAndModify. Verify the preexisting rows.
- In pipeline updates evaluate `$set`, `$addFields`, `$unset`,
  `$project`, `$replaceRoot` and `$replaceWith` in sequence in the listed
  cases. Keep `let` at command scope and `c` local to each update.
  For bulkWrite use `updateMods` and per-operation `constants`. Check
  individual `filter`, `multi`, `upsert`, `hint`, `sort`, `collation`
  and `arrayFilters` settings. Also check the command-level
  `bypassDocumentValidation`, `comment` and `maxTimeMS` controls.

### C write paths

The `mongoc_collection_` entry points are `insert_one`, `insert_many`,
`update_one`, `update_many`, `replace_one`, `delete_one`, `delete_many`
and `find_and_modify_with_opts`. Match started events, return status,
counts, reported identifiers and subsequent queries. For a generated
ObjectId require the same value in the command, reply and stored document.
In the selected cases, default C validation rejects replacement keys
in `update_one` and modifier keys in `replace_one` before dispatch.
For item errors preserve partial results in the acknowledged reply.

`mongoc_collection_create_bulk_operation_with_opts` and
`mongoc_bulk_operation_execute` exercise collection write grouping through
the 16 MiB boundary. The separate client-level `mongoc_bulkwrite_execute`
uses insertOne, updateOne, updateMany, replaceOne, deleteOne and deleteMany
models. Index namespaces by first use and invert `verboseResults` to obtain
`errorsOnly`. Verbose results default off and `ordered` defaults on.
Check int64 summary totals and original indexes for verbose successful
operations. An acknowledged duplicate can leave a partial result only
when some write succeeded. Validate stored data independently.

A 100001-item client bulk splits at 100000, with one operation id and
counts spanning both commands. Two 8 MiB identifiers force result
pagination. Match each upsert id and read back both. Reject an empty
client bulk, an unacknowledged ordered or verbose bulk and a single model
too large to fit locally, with no bulk command or partial result.

## Source decisions for overlapping predictions

The [source hierarchy](../completion.md#evidence-and-decisions) keeps the
public requirement and the pinned release behavior separate where they
differ. The decisions below specify the controlling observation for this
profile. Preserve both comparisons and their distinct rule IDs. The
versioned source prefixes below follow [origins.json](../origins.json).
C source and document filenames are relative to
`libmongoc/src/libmongoc/src/mongoc/` and `libmongoc/src/libmongoc/doc/`.

### Multi-update with sort

Use `update.sort_multi` and `client.crud_many_sort` for
`driver-arg_Collection_updateMany_sort_set`. The prohibition in
`manual/reference/command/update.txt#L149-L157` and
`drivers/crud/crud.md#L1251-L1261` has an explicit command rejection test at
`release/jstests/core/write/update/updateOne_sort.js#L333-L338`.
The C parser preserves the option in the extra document
(`mongoc-opts.c#L802-L810`, `mongoc-collection.c#L1644-L1654`).
On failed commands `mongoc-write-command.c#L594-L607` stores the raw
reply. Its result builder at lines 1085–1139 appends `errorReplies` and
includes item and concern arrays only when populated on this helper path.
Require false, code 9, zero counts and one raw error. Keep
`client.crud_sort_item` as the broader reading of the error-array prose
at `mongoc_collection_update_many.rst#L35-L51`. The release test
specifically identifies the error as a command failure.

### Delete limits

`option.limit_number` controls integer 0 or 1 and the three numeric
counterexamples. See `manual/reference/command/delete.txt#L168-L180` and
`release/src/mongo/db/ops/write_ops_parsers_test.cpp#L461-L497`,
including array and sequence forms. In C, `client.option_pair` binds
`mongoc_database_command_simple` to the server reply and error
(`mongoc_database_command_simple.rst#L18-L39`,
`mongoc-database.c#L181-L207`).

**Separate malformed-input comparison.** Keep
`write_type_delete_deletes_limit` and
`driver-write_type_delete_deletes_limit` outside the integer-domain
promise. Their second through fourth positions compare a generic binary
value, an intervening read and a legal repeated deletion of the same
unique key. The manual specifies an integer. `option.limit_binary`
predicts rejection and unchanged storage from that constraint.
`release/src/mongo/db/ops/write_ops.idl#L45-L53` declares a custom
decoder with BSON type `any` and a 0-or-1 value contract. The published
negative tests above cover only numeric values. They establish no
conversion from binary. Keep `option.limit_execution`, `option.limit_effect`
and `client.limit_effect` as conditional checks. If execution occurs, the
first delete affects one row, only the other row survives and the next
delete affects zero. Both legal limits have this same outcome for a unique
selector, so the comparison cannot identify a coercion. V1 gives no
acceptance or storage guarantee for this malformed input.

### Cursor options at the public C boundary

- Use `client.setter_find` for `driver-window_mapping_*`. The legacy
  transformation in `client.setter_mapping` omits zeroes and can supply
  a batch size equal to an absolute negative limit
  (`drivers/find_getmore_killcursors_commands/find_getmore_killcursors_commands.md#L153-L177`).
  The C setters store an explicit zero, and a negative limit sets its
  magnitude and `singleBatch` without assigning a batch size
  (`mongoc-cursor.c#L1264-L1273` and lines 1303–1336). Distinguish
  omission from explicit zero in the first command. A zero first batch
  can require a continuation during the first advance.
- Use `client.cursor_limit` for the initial command in
  `driver-full_limit_1_1_full` and `driver-full_limit_1_1_short`.
  `client.cursor_adjusted` captures the general requirement to add one
  when the supplied positive limit equals the batch size
  (`drivers/crud/crud.md#L940-L944`). For the 2.6.1 helper,
  `mongoc_collection_find_with_opts.rst#L18-L30` describes arbitrary BSON
  options. The copy, first dispatch and append paths preserve both values
  (`mongoc-cursor.c#L355-L361` and lines 820–831,
  `mongoc-cursor-find.c#L27-L39`, `mongoc-cmd.c#L115-L178`).
  The final rows alone cannot distinguish these requests.
- For the exact limits in `driver-full_limit_3_1_full` and
  `driver-full_limit_4_2_full`, apply the [ordered scan decision](../validation/core-v1/README.md#revisions-and-decisions)
  for `cursor.limit_exhaust`. Keep `cursor.full_limit` as the independent comparison.
  With a terminal id of zero, `client.limit_batches` requires no more
  requests. `client.limit_open` predicts a live id and then a final
  size-one continuation yielding an empty batch. The C source branches
  on the id after buffered rows drain (`mongoc-cursor-find.c#L43-L69`).
  If an id is still live and no limited rows remain, it requests one
  (`mongoc-cursor.c#L139-L149` and lines 1562–1573). This client branch
  alone cannot establish which id the server must return.

## Deferred scope

Other options and combinations remain outside this section unless another
V1 entry names them. The handshake exception is limited to the documented
initial exchange. Defer legacy CRUD opcodes, exhaustive compression and
streaming modes, malformed frame handling, arbitrary server configuration,
certificate rotation, external identity providers, user administration,
cursor timeout races, tailable reads, broader collation and regex domains,
arbitrary BSON nesting limits and file APIs. Ordinary binary documents and
bulk boundaries remain required independently of GridFS. Sessions,
transaction recovery, catalog operations and broader aggregation semantics
have their own V1 entries.
