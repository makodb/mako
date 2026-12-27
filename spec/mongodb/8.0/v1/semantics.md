# V1 document semantics

[semantics.json](semantics.json) sets the required observations for ordinary
collections on a private MongoDB Community 8.0.38 standalone. Use the
[pinned sources](../origins.json), including libmongoc 2.6.1, and the
[line references for each rule](../rules.json). Take the exact input and
prediction from each named [history](../histories.sha256). The
[register](register.json) identifies the applicable calls and steps.
The [exchange contract](exchange.md) supplies the basic CRUD, BSON and
cursor cases. The [recovery contract](recovery.md) covers sessions and
transactions.

The scope is finite. The promises below apply to the operand types,
combinations and initial states in the named programs. Every primary
prediction in a selected history is required, including setup, rejection,
continuation, post-image and final readback. A test of a malformed option
covers that failure and its valid control. It grants no general support for
the rest of the option's domain.

## How to read the predictions

* Begin each isolated history in its declared namespace and maintain the
  committed documents by `_id`, catalog entries, validator and live cursors.
  A read observes that state. A successful change updates it before the
  next statement. Assert the complete sorted rows where the program asks
  for them, including missing fields, BSON types, array order and duplicates.
* Compare ordered results where the specified sort has a unique key tuple
  or an operation defines the sequence. For unordered listings, distinct
  values, unranked joins and group results compare the required members
  and multiplicities. Preserve an opaque UUID or cursor binding across
  observations where specified. [Pattern definitions](../mongo80/terms.py)
  say which extra reply fields, alternative types or orders are admissible.
* In the [paired argument checks](../mongo80/option_pairs.py), replace one
  constrained argument with BSON binary subtype zero. Require an error
  code and message, no result cursor or item-level errors, the typed control
  and the expected surviving data or metadata. Specific codes apply where
  the rule fixes them. A C server error must agree with the reply.
* For monitored C calls check the emitted database, command, argument
  values and event sequence as well as the return value, error and rows.
  A simple database command can return true for an acknowledged command
  containing a failed write item. Check `writeErrors` in that reply.
  The high-level update helper instead reports its modeled write error.

## Selection and projection

[Read predicates](../interface.md#values-and-predicates) select documents.
The same examples constrain [`find`](../mongo80/path_cases.py),
`$match`, counts, distinct inputs and the selectors of modifying commands
where the register names those paths.

| Form | Required behavior within the examples |
|---|---|
| Direct equality, `$eq`, `$ne`, `$in`, `$nin` | Compare numbers across the selected BSON numeric types. Preserve object key order and array order. A scalar may match an array member. Negation complements the corresponding positive predicate, including its treatment of missing. Membership takes a list. |
| Null, `$exists`, `$type` | Null equality includes absent paths and arrays containing null. Existence distinguishes absence from explicit null. Test selected aliases, codes and lists of selectors, including array and member types. Reject type code 256. |
| `$gt`, `$gte`, `$lt`, `$lte` | Bracket ordinary scalar comparisons by compatible type. Use the [compound operand cases](../mongo80/comparison_cases.py) for lexicographic arrays and objects compared in field order. Apply MinKey and MaxKey across types. Strict null bounds match nothing. Inclusive null bounds follow null equality and exclude BSON Undefined in the named cases. |
| `$and`, `$or`, `$nor`, `$not` | Ordinary sibling conditions conjoin. Check all, any, none and predicate negation, including nested clauses. Reject the selected malformed operand arrays. |
| `$all`, `$elemMatch`, `$size` | Require all listed tests, with no match for an empty `$all`. Independent comparisons may match separate members. `$elemMatch` binds one member. Size counts exactly, including zero. Reject negative size. |
| `$mod`, `$regex`, `$options` | Use the dividend's sign for integral remainder. Reject a text divisor. The exchange cases cover the literal prefix and ASCII case-insensitive patterns. |
| `$expr` | Evaluate the [full field operands](../mongo80/selector_cases.py), preserving array order and distinguishing missing from null. Bind command `let` through logical branches. Reject undefined variables and the selected forbidden uses in element matches, array filters, pull predicates and upsert selectors. |
| `$jsonSchema` | Limit this promise to the validator under [Collection state](#collection-state). |

For dotted reads, traverse eligible embedded documents and distinguish a
missing child from an empty intermediate array or a skipped scalar. A
numeric path component can select an array position and literal numbered
fields in member documents. The [path programs](../mongo80/path_cases.py)
fix the depth, selected arrays, query and exact identifiers. Compare each
forced forward natural scan with the corresponding projection from
`$match` and, where defined, repeat the find using the named index.

In [scalar sorts](../mongo80/bson_cases.py), order the selected values as
MinKey, null or missing, numbers, strings, binary data, ObjectId, Boolean,
date, timestamp and MaxKey. Use simple string order, and binary length,
subtype and bytes in that order. Reverse the primary direction when
requested while keeping the ascending `_id` tie breaker. Check both indexed
and unindexed reads. Apply skip before limit. The find limit of zero leaves
the read unbounded.

Projection flags include or exclude fields and retain `_id` unless
suppressed. [Nested inclusions](../interface.md#projecting-nested-fields)
keep selected descendants and eligible empty structures, skip scalar
branches in arrays and leave absent parents absent. Exclusion preserves
siblings. Positional `$` returns the first matched element. Projection
`$elemMatch` evaluates its own predicate and omits a field with no matching
element. A one-argument `$slice` takes a clipped prefix or suffix. The
pair takes a clipped window from a signed offset. Check these projections
on the [selected atomic images](../mongo80/projection_cases.py) separately
from storage. Reject the mixed and conflicting projections in the exchange
cases before mutation.

## Document changes

Apply the [state transitions](../interface.md#state-transitions) in
statement order. A default single change selects at most one document.
`multi` changes all matches, with one count per document. An inserted
upsert contributes to `n` and its reported identifier, never `nModified`.
Ordinary replacements preserve a matching identifier. A default atomic
update returns the prior image, `new` true returns the new image, and a
missing prior image is null. For the ordered update and delete examples
with an unknown variable in the second selector, require error 17276 at
index 1. Retain the first change and skip the suffix.

* `$set` creates missing document parents. `$unset` removes fields while
  preserving siblings. In [numeric writes](../mongo80/write_path_cases.py)
  a canonical numeric component is a key in a document or an offset in an
  array. Extend with intervening nulls and create a document if the path
  continues. Clearing an array slot writes null at that position. A missing
  slot stays absent. Reject descent through the selected scalar with 28
  and identifier replacement or removal with 66.
* The [modifier programs](../mongo80/histories.py) cover `$inc`, `$mul`,
  `$min`, `$max`, `$rename`, integer `$bit` and `$setOnInsert`. A missing
  increment target starts at the increment, a missing multiplication target
  at numeric zero. Compare extrema, move a present field, apply the selected
  integer mask, and apply insert-only changes solely on insertion.
* `$push` handles one value or `$each`, applying `$position`, `$sort` and
  `$slice` in that order. `$addToSet` suppresses duplicate additions.
  `$pull` and `$pullAll` remove matching values. `$pop` removes one end
  according to sign. Exercise the [invalid argument controls](../mongo80/update_constraints.py)
  for numeric and array targets, member lists and zero pop.
* `$` binds the first matching element. `$[]` selects all elements.
  `$[<identifier>]` binds the corresponding `arrayFilters` predicate.
  [Nested changes](../mongo80/filtered_cases.py) evaluate filters at each
  depth on the preimage. Merge siblings and disjoint selections. Count a
  no-op as zero modified. Reject a common leaf with 40 even if earlier
  positions were eligible. Leave the entire document as it was.
* Check repeated, missing, unused and ambiguous bindings separately.
  An inserted positional upsert starts with the equality array. Failure
  to supply that equality leaves no inserted row and reports 2.
  For the selected modifier failures check a single indexed error with
  zero counts for `update` versus command failure for `findAndModify`.
  The next read must match the valid control.
* Pipeline updates use `$set`, `$addFields`, `$unset`, `$project`,
  `$replaceRoot` and `$replaceWith` in the sampled sequences. Evaluate the
  command's `let` or statement constants `c` in scope. Combining
  `arrayFilters` with a pipeline fails with 9.

## Counts, distinct values and explanations

| Command | Inputs and observable result |
|---|---|
| `count` | On the private, quiescent collection count the selected documents after `skip` then positive `limit`. Omitted query uses the collection, omitted skip starts at zero and omitted limit leaves the remaining count. Test typed and malformed `query`, `skip` and `limit`. |
| `distinct` | Supply a string `key`. Omitted `query` and `{}` select all rows. Apply a predicate to each **whole document**, then walk the path and expand each terminal array one level. Return one actual contributing BSON value per comparison class in any order. The empty case returns an empty array. A document key or string query fails with 14, an embedded null byte in the key with 31032. Retry the valid request after each. |
| `explain` | Send a nested command with omitted or explicit `verbosity` and the selected BSON `comment`. Cover `find`, `count`, `distinct`, read-only `aggregate`, a single `update` or `delete` statement, and `findAndModify` update and removal. Reject unknown and binary verbosity values. |

The [C count programs](../mongo80/crud_counts.py) distinguish an explicit
legacy read command from `mongoc_collection_count_documents`. The helper
sends `$match`, supplied skip and limit stages, then groups with `$sum` of
one. Compare the int64 result. For `mongoc_collection_estimated_document_count` require
`count` without query, skip or limit and the fresh collection size, with
`maxTimeMS` omitted or zero. This check gives no accuracy bound during
concurrent changes.

Use [distinct table examples](../mongo80/distinct_cases.py) 1, 5, 9–12,
14–17, 19 and 21. Compare the collection before indexing, a natural scan
after indexing and an unhinted indexed request. Accept ordinary hints by
name and key. A forced sparse index with no entries produces an empty set.
A nonexistent hint gives 2 and the required diagnostic. Check the next
unhinted result. The [index-specific exceptions](../interface.md#distinct-values-with-and-without-indexes)
for missing keys, empty leaves and nested arrays are outside this set.

For [explanations](../mongo80/explain.py), `queryPlanner` omits execution
statistics. `executionStats` requires completed work counters and the
execution stage tree, without trial statistics. `allPlansExecution` and
omitted verbosity also account for trial statistics when plans compete.
Allow either classic or slot-based winning plan roots. Require the
namespace, selected plan and the modeled returned count where specified.
Accept optimized or staged pipeline explanations. After each hypothetical
write check that every stored row still has its original value.
Optimizer choices, exact timings and the number of candidate plans remain
unconstrained except for the explicit predicates.

## Aggregation

Use the [read-only pipeline programs](../mongo80/aggregate_cases.py) and
the [aggregation model](../interface.md#aggregation). An ordinary collection
request has an ordered `pipeline` and a `cursor`. Apply each stage to the
previous stage's output and keep the unconsumed suffix for `getMore`.
Check small inputs with `allowDiskUse` omitted, true and false. Accept
the selected `hint` by name or pattern, structured `comment`, explicit
`maxTimeMS` of zero and command `let` bindings. Pair the six arguments in
`semantics.pipeline-types` with malformed binary controls. The C
aggregation helper accepts the sampled pipeline array and wrapped
document forms. Require the ordered BSON operands in the started event
and the predicted cursor rows.

On `aggregate`, the `explain` flag set to true admits an explanation without
`cursor`. False with a cursor requests ordinary rows. Under Stable API v1
strict mode the presence of either Boolean fails with APIStrictError.

### Required stages

| Stages | Semantics and limits |
|---|---|
| `$match`, `$sort` | Filter by the named predicates and order on the listed ascending or descending keys. Reject an integer predicate, empty ordering and direction zero. |
| `$skip`, `$limit` | Exercise positive counts through the signed 64-bit maximum. Skip beyond the end yields no rows. A limit above the input size passes all rows. Reject the tested negative and overflowing counts, fractional skip and zero limit. |
| `$project` | Apply projection flags or compute selected fields. Retain `_id` by default. Reject empty and mixed inclusion/exclusion specifications in the named cases. |
| `$set`, `$addFields`, `$unset` | Evaluate sibling assignments from the same input. Later stages see the new fields. Remove a named field or a list. Reject a string assignment specification or empty unset. |
| `$replaceRoot`, `$replaceWith` | Replace the document with the evaluated `newRoot` or direct expression. Reject missing `newRoot` and a scalar replacement result. |
| `$group` | Emit one row per evaluated `_id`, including constant or dotted path keys. Require a group key and valid accumulator fields. The output has no inherent group order. |
| `$count`, `$sortByCount` | Emit one smallest-width count under the requested name for nonempty input and no row for empty input. Reject empty, dollar-prefixed and dotted names. Frequency grouping orders by decreasing count with ties unconstrained. |
| `$unwind` | Accept a path or the selected options document. Expand every array occurrence in place. A non-null scalar contributes one row. By default discard missing, null and empty inputs. With `preserveNullAndEmptyArrays` true retain empty or missing as absent and null as null. `includeArrayIndex` gives an int64 position or null for scalar or preserved inputs. Reject the malformed path, flag and index cases. |
| `$lookup` | Use `from` and `as` with equality fields or a sampled foreign pipeline. Replace the destination with the result array. Retain a row with an empty array when no foreign document matches. Check command and per-row `let`, nested joins and ordered foreign filtering, projection, count and limit. |

For [multikey joins](../mongo80/multikey_joins.py), take the union of
eligible local keys from a simple or dotted path, defaulting to null if
none exist. On the foreign side compare the full terminal array and its
immediate members. Missing keys can match null. A local null does not
match a foreign empty array. Include each matching foreign document once,
even when multiple elements match. Check membership without a foreign
sort and order with one. Repeat unindexed and with ascending and
descending foreign indexes in the raw programs. The C cases use the
ascending index. Verify both source collections after the joins.
The [unwind programs](../mongo80/facet_cases.py) test a batch split using
the element position to break ties.

### Required group accumulators

* `$count` with an empty document counts every input, as does `$sum` of
  one. `$sum` and `$avg` ignore nonnumeric operands, including array
  values in these groups. No numeric input yields zero and null,
  respectively. Check widening an int32 sum to int64, mixed double sums
  and double averages in the selected examples.
* `$min` and `$max` take the least and greatest present non-null operands.
  Without an eligible input return null.
* After the specified sort, `$first`, `$last`, `$firstN` and `$lastN`
  select endpoints or at most `n` values in stream order. Preserve null
  and represent missing as null. `$push` collects present values with
  repetitions. `$addToSet` checks membership without an ordering promise.
  Reject the selected array arguments to unary accumulators.

### Required expression operators

| Family | Expressions and boundaries |
|---|---|
| Values and branching | `$literal`, `$ifNull`, `$cond`, `$switch`. Resolve field paths, command and join variables, `$$ROOT`, `$$CURRENT` and `$$REMOVE`. Use a fallback for missing or null inputs, evaluate the selected conditional branch and take the first matching switch case or default. |
| Comparison | `$cmp`, `$eq`, `$ne`, `$lt`, `$lte`, `$gt`, `$gte`. Compare complete operands using BSON ordering on the tested domain. |
| Boolean | `$and`, `$or`, `$not`, `$allElementsTrue`, `$anyElementTrue`. Check false, zero and null as false, arrays as true, empty conjunction as true and empty disjunction as false. Test array members at the first level. |
| [Arithmetic](../mongo80/numeric_cases.py) | `$abs`, `$add`, `$subtract`, `$multiply`, `$divide`, `$mod`, `$pow`. Check finite operands, integer promotions, binary64 division and remainders with the dividend's sign. The power case is integer exponentiation. |
| [Array access](../mongo80/array_cases.py) | `$arrayElemAt`, `$size`, `$isArray`, `$in`, `$indexOfArray`, `$slice`. Check negative offsets, omission past the end, membership of whole elements, bounded first index and clipped slices. Reject the listed scalar inputs, invalid arity and negative search bounds. |
| Array construction | `$range`, `$zip`, `$reverseArray`, `$sortArray`, `$concatArrays`. Range excludes the end and rejects zero stride. Zip takes the shortest length by default, or longest with nulls or a matching defaults vector. Check scalar directions and ordered document keys. |
| Iteration | `$map`, `$filter`, `$reduce`. Bind `$$this` or the named element and `$$value` for the running fold. Retain input order. Filter limits can be positive, null or omitted. Reject zero. Empty reduction returns its initial value. Check missing, null and nested inputs. |

The other areas use three additional operators for narrow observations.
`$bsonSize` measures the document at the BSON capacity boundary.
`$listLocalSessions` and `$listSessions` observe UUID-filtered session
state on the configured session-store profile. Their inputs and promises
are confined to the exchange and recovery histories.

## Collection state

[Catalog histories](../mongo80/catalog_cases.py) own their test database.
Compare listing membership independent of creation order. Use the
[paired option tests](../mongo80/catalog_option_pairs.py) for invalid
`validator`, listing `filter`, `dropTarget` and removal `writeConcern`
types. Each must leave the old state intact. Require the distinct effect
of the accepted control.

| Command | Required transitions and observations |
|---|---|
| `create` | Create an ordinary collection with the unique `_id` index. An identical repeated create succeeds without erasing documents. Cover the explicit query validator, `validationLevel` and `validationAction` below. |
| `listDatabases` | On admin, use the exact-name `filter` with `nameOnly` true. Return only the name on a hit and no entry on a miss. Test BSON comments and both `authorizedDatabases` flags without access control. |
| `listCollections` | Filter by name on the selected database. With `nameOnly` true return name and type. Full listings check the ordinary collection's options, primary index and UUID. Cover both `authorizedCollections` flags without access control and the selected comments. |
| `collMod` | Update the validator policy or toggle `index.hidden` on the named index. A visibility change reports the old and new values. Repeating the setting omits those change fields. |
| `renameCollection` | Send fully qualified names on admin with explicit acknowledged write concern and the selected comment. A move to a free name preserves UUID, rows and indexes. An occupied destination rejects omitted or false `dropTarget`, preserving both collections. True replaces the destination. A continuation on the old namespace fails. |
| `drop`, `dropDatabase` | Remove the ordinary collection and its indexes, or every collection of the private database. Check the filtered listing afterward. A recreated collection has no old data or secondary indexes. Include the selected BSON comments and explicit acknowledged write concern controls. |

The [C catalog helpers](../mongo80/catalog_client.py) distinguish cursor
rows, string vectors and collection existence, including empty results.
The existence call clears the prior error on success. A successful
[C rename](../mongo80/renames.py) updates the existing handle. Check the
retained name on failure. A target containing a dollar sign fails locally
without sending a command.

### Validation

Under strict error policy, require a nonnegative `score` for the specified
create case and a string `x` for the atomic case. Invalid insert and update
items report 121. A rejected atomic command carries the failing identifier
and validation details. Keep the original document. Explicit
`bypassDocumentValidation` applies to that write only. Under `warn`
acknowledge the otherwise invalid insert. The log text is outside scope.

For [schema changes](../mongo80/schema_cases.py), apply `$jsonSchema` to
an object requiring `v`. Its `properties` entry has type number, exclusive
minimum −1, inclusive maximum 3 and `multipleOf` 0.5. The title and
description annotate the constraint. `moderate` checks inserts and edits
to previously valid documents, permits edits to invalid rows and protects
them after repair. Switching to `strict` also checks edits of an invalid
preimage.

## Index state

* `createIndexes` accepts the selected named ascending or descending
  single keys and ordered compound definition. Check the reported counts
  before and after creation. An identical definition is inert. Check
  explicit and derived names in a C batch. Test `unique`, `sparse` and
  `hidden` in their registered combinations.
* For a regular unique scalar index, a missing key and null conflict.
  Sparse uniqueness excludes missing keys and retains explicit null.
  Reject a duplicate build without publishing its definition. After key
  repair require a successful build. An atomic upsert conflict fails with
  11000 and key details. Dropping a unique index releases its constraint.
* A hidden index remains listed, maintained and unique. Reject hints by
  name and key pattern while hidden. Once revealed, require reads to
  include eligible intervening inserts. Omit the hidden flag when false.
* `listIndexes` returns the required names, ordered key definitions and
  enabled options, omitting legacy `ns` in each definition. For
  [batched listings](../mongo80/catalog_options.py) cover positive
  `cursor.batchSize` of one and two. Consume each entry once, keep the
  cursor live while entries remain and check exhaustion or cancellation.
  The C helper yields an empty cursor for an absent collection.
* `dropIndexes` accepts a secondary name, one unambiguous key pattern,
  one or two distinct names, or the star selector for all secondaries.
  Retain `_id_` and all documents. Reject identifier removal. A missing
  name in the selected pair yields 27 with neither index removed.
  For the three index commands include the specified BSON comments and
  malformed binary checks on `indexes`, `cursor.batchSize` and `index`.

### Compound unique keys

The [ordinary collection model](../mongo80/compound_unique.py) and
the `tuple.*` and `client.tuple_*` rules use the pinned
`manual/core/index-unique.txt` lines 68–100, 115–117 and 145–153.
Use the ascending key in field order `tenant` then `slot`. For a scalar
slot let `S(d)` contain just that value. For an integer array let `S(d)`
be its set of members.

`K(d) = { (d.tenant, s) | s ∈ S(d) }`

For distinct document identifiers `i` and `j` require
`K(dᵢ) ∩ K(dⱼ) = ∅`. Repeated slots inside one document contribute a
single key. The stored array retains all occurrences. Different tenants
may share a slot. An update checks the entire candidate set against
**other** documents before replacing the old document and its keys.

1. `tuple_write` builds on two tenants sharing slot 1. An ordered
   three-item insert accepts the first, reports duplicate 11000 at
   position 1 and skips the third. Check the retained prefix. Reuse the
   skipped identifier in a valid insert with repeated array elements.
   A proposed array containing one free and one occupied slot fails as a
   unit. Reuse the free slot immediately, check an unchanged self-update
   and reuse the old key after a successful change.
2. `tuple_build` attempts the build over a scalar and array sharing a
   tenant and slot. Require command failure 11000 and only the primary
   index. Repair the scalar, rebuild and reject a new collision.
3. The paired `driver-` histories issue the same commands through
   `mongoc_database_command_simple`. Check the catalog after each build
   and exact document images after each attempted build or change.
   [Offline counterexamples](../../../../tests/mongodb/contract/test_compound_unique.py)
   exercise wrong error positions, partial application, array loss and
   incorrect index definitions. These ordinary collections have no GridFS
   dependency.

### Persistence and exclusions

`rename_restart`, `indexes_hidden_restart` and `schema_reopen` flush the
private standalone and restart from its store. Verify the moved identity
and contents, hidden unique constraint and moderate validator respectively,
then check later reveal and strict-policy behavior. The `fsync` calls here
and the one `validate` call in `catalog-lifecycle` are checked fixture
assertions. They provide no general administrative API guarantee.

This area excludes other stages and expressions, writes from aggregation,
views, non-simple collation, specialized indexes, parallel-array indexing,
concurrent DDL, resource exhaustion, spilling and plan selection guarantees.
The broader [interface](../interface.md) records additional experiments.
They do not extend the V1 obligations.

## Selection history

The first freeze linked 54 behaviors to 398 standalone histories. Revision
two retains them and adds `distinct_syntax` and `driver-distinct_syntax`
for explicit query omission, plus `driver-keys_top_direct`,
`driver-keys_path_direct` and `driver-unwind_indices` to check aggregation
through the C helper. This brings the area to 403 histories. The query
error description follows the existing text divisor in
[the predicate inputs](../mongo80/query_constraints.py). This correction
changes no operand or expected result.
