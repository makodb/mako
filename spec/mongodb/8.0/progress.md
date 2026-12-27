# Contract milestones

This log records coverage of the [roadmap](../../../docs/architecture/mongodb-8-roadmap.md).
Use `coverage --details` for the current inventory. Keep the verdicts of
each deployment separate. Counts below identify historical checkpoints.

## Core V1 release

The [scope register](v1/README.md) and [reference results](validation/core-v1/README.md)
cover 142 behaviors on six profiles. The release selection at
`c408abca5a` passed 6,637 required positions with 3,300 C call positions.
The full contract snapshot `524e8b388cc3510b` contains 5,943 rules
and 23,895 histories. The reference run targets only the V1 selection.

## 1. Source inventory

The source-only extractor reproduced the inventory from a new download and
a verified cache. It covers 161 command pages, including three removed
entries, and 271 operator pages. The C inventory lists 677 exported function
declarations and 435 unified suites. There are 641 candidate field-table rows.
Nine row labels are placeholders or compound examples that need review.
See [inventory limits](README.md#inventory-format) before using these counts.

## 2. Standalone core

Spec `b4242bb3ad2f0d13` has 51 rules with witnesses. It models parts of
11 server commands and nine C entry points. All 22 offline tests passed.
The plan contains 425 raw wire operations and 21 C API calls.

- The memory target passed the standalone core gate using the shared
  listener and in-memory store.
- The production binary passed its standalone core gate in a new directory.
  This checkpoint exercised a single process lifetime.
- MongoDB 8.0.38 passed the independent source validation gate.

This closes the selected core slice. Neither endpoint supplies expected
values. The remaining 147 non-removed command pages lack raw witnesses at
this checkpoint. No whole command is certified.

## 3. Document semantics

The option ledger classifies request paths and results with source lines.
Two persistent histories check recovery after journaled writes and explicit
flush. The selector slice adds 36 queries across arrays, nested documents,
null and absent fields, numeric types and logical predicates. Offline
counterexamples distinguish whole-document order and same-element predicates.
Write histories cover sorted selection, before and after images, replacements,
scalar and array modifiers and positional updates. The C driver model also
checks sorted replacements and comment propagation. The source extractor
audits 22 applicable examples from 12 CRUD files, separately identifying
12 examples for other versions.

Five catalog histories cover ordinary creation, filtered discovery, rename,
drop, single-key indexes, visibility, uniqueness, schema validation and
document counts. Five bulk histories cover multiple namespaces, independent
unordered writes, stopping on error, filtered results and continuation.
The published C tests resolve the [per-item upsert count](interface.md#multi-namespace-writes)
for single updates. Open work includes broader DDL options, multikey
behavior, deeper query and update operators, bulk and aggregation cases.

Spec `7d06ad9739f39f4b` adds the libmongoc client bulk API. The source
audit now checks 39 examples in 17 files, marks 12 for other versions
and leaves three for future work. All 48 offline checks passed. Across
121 rules there are partial witnesses for 25 commands, 70 of 435 candidate
option paths and ten C calls. The memory profile passed 710 steps in 116
histories. Durable Mako passed 718 steps in 118 histories, including
recovery. The independent MongoDB 8.0.38 check passed its 118 histories.
There are 133 non-removed commands without a raw witness at this point.

Four aggregation histories exercise counts, grouped numeric results,
ordered folds and sets. The [aggregation domain](interface.md#aggregation)
records restrictions on key types, input order and arithmetic.
Another history covers read-only aggregation options. The C model checks
both pipeline forms, the distinction between an omitted option and false,
and comment propagation during cursor iteration. The source audit checks
46 driver examples in 19 files. Resource limits and actual disk spill
are still open.

Spec `2c162c83ca1073d8` covers computed projections, document replacement,
conditional expressions and command and local variables. Its 157 rules
cite 78 operator pages. All 56 offline checks passed. The memory target
passed 126 histories and durable Mako passed 128. MongoDB 8.0.38 passed
128 independent source checks. Each persistent profile includes two
controlled recovery histories. The C source audit now checks 47 examples
in 20 files. Four examples in selected files are open.

Pipeline writes reuse the same expression and document transformation
rules across update, findAndModify and bulkWrite. Public collection
and client bulk APIs check array encoding. The source audit covers 51
applicable examples across 23 selected files.

Spec `b49f86f817fe14e1` adds index builds over existing keys, rejected
atomic writes and C find-and-modify options. The 173 rules include partial
witnesses for 25 commands, 81 candidate option paths and 13 C entry points.
The audit checks 68 published examples across 33 files. Memory passed 815
steps and durable Mako passed 823. MongoDB 8.0.38 passed 823 steps in its
standalone profile. The remaining 133 commands are visible in
`coverage --details`.

### Capped collections

Spec `6b9dfe161c0b861d` adds capped count and byte bounds, resizing,
cloneCollectionAsCapped, convertToCapped, scan policy and recovery.
All 173 offline checks passed and the source gate verified 649 documents
and libmongoc. The contract has 392 mandatory rules, 52 partial commands
and 123 witnessed option paths.

**Open mandatory review for `capped.exempt`.** The
[8.0 parameter documentation](https://www.mongodb.com/docs/v8.0/reference/parameters/#mongodb-parameter-param.notablescan)
explicitly exempts capped collections. The independent 8.0.38 check
failed the filtered read at step seven of `capped_scan` after verifying
the collection was capped, the setting was active and an unfiltered
read succeeded. It passed 84 of 85 steps and returned 1. The rule
remains mandatory. Memory Mako passed 74 steps and durable Mako passed
85 steps. Both returned 3 pending review. No implementation change
was made from the independent failure.

Spec `611aa2af5047d7aa` adds raw and C tailable cursor iteration.
All 177 offline checks and source verification passed. The memory,
durable and independent 8.0.38 runs each passed six tail histories
with 118 steps, including three C cursor lifecycles. The contract
has 406 mandatory rules, 45 partial C calls and 128 witnessed option paths.

The first `reads` contract adds five histories with 37 observations for
index bounds, key-only scans, opaque record identities, command variables,
disk-use flags and an unbounded timeout. The offline audit checks four
additional published C examples. One older-version example is excluded.
Both Mako profiles initially stopped three histories at the first bounded
find (20/37 observations passed in each). The independent MongoDB 8.0.38
source check passed all 37. The rules require the range independently of
the server's choice of physical execution plan.

Rules in `4fc346969` and `f776b1ff0` guided Mako change `bce54849c`.
The explicit scan interval survives duplicate endpoints and pagination
in both directions. Six focused Rust tests, formatting and Clippy passed.
Spec `f0c674f1bf49f16a` adds three C histories for buffering, signed
limits, resizing, clean exhaustion and a repeated advance after completion.
The expanded `reads` suite passed nine histories and 171 steps in memory,
nine and 171 on durable Mako, and nine and 171 on the independent 8.0.38
check. All 187 offline tests passed. These results leave compound bounds,
non-integer endpoints, exact full terminal batches and exhaust mode open.

Spec `df391afbab884efa` adds collation to reads, individual writes,
collection creation and index definitions. It tests case and accent
distinctions, numeric ordering, index inheritance and overrides, rejected
builds, failed inserts, public C helpers and recovery. All 192 offline
tests passed. The memory profile passed nine histories and 67 steps.
Durable Mako passed ten histories and 76 steps including a restart.
The independent MongoDB 8.0.38 check passed ten histories and 76 steps.
This is a finite comparison domain with original strings in results.

Spec `c9b8e289ee590bb5` adds bulk operation, command and client options.
The `bulk-options` suite passed seven histories and 35 steps on memory,
seven and 35 on durable Mako and seven and 35 on the independent 8.0.38
check. All 197 offline tests passed. The source audit checks selected
assertions from 131 examples, including 35 limited to versioned API
fields. Of 157 selected examples, 25 target other versions and one
aggregate output case remains open. Of the extracted bulk option paths,
only `nsInfo[].encryptionInformation` lacks a raw input witness. This
does not establish size-based splitting, arbitrary hints, combined
constant scopes or complete error precedence.

Spec `7bd600086b66a24e` checks terminal `$out`, same- and cross-database
replacement, empty results, failure atomicity, validation bypass, copied
unique indexes, C cursor behavior and restart. Memory passed nine
histories and 69 steps. Durable Mako passed ten histories and 80 steps.
The independent 8.0.38 check passed ten histories and 80 steps.
All 202 offline tests passed. The source audit now includes the output
example with `let`. Of 157 selected examples, 132 have checked
assertions and 25 target other versions.

### Merge action combinations

Spec `a0493b91cb677e85` checks the [8.0 merge stage](https://www.mongodb.com/docs/v8.0/reference/operator/aggregation/merge/),
alternate keys, incoming variables, mixed validation failures and
inherited read concerns on both output stages. Of 166 selected examples,
141 now have checked assertions, 35 limited to versioned API fields.
The independent 8.0.38 check passed 29 of 30 histories and 152 of 155
steps. The acceptance claim for one action pair needs review.

**Open source review for `merge.inert_accept`.** The stage manual lists
`keepExisting` and `discard` separately. It does not say whether they
can be paired. Preserve the original acceptance prediction under review.
Require unchanged input and destination and either rejection or an
empty result cursor. Both actions have mandatory witnesses in other
pairs. No server error identity is inferred.

Spec `dc7b16a2059b6209` passed 209 offline tests and verified 662
documents and libmongoc 2.6.1. The independent 8.0.38 run passed all
30 mandatory histories and 155 steps, returning 3 for the open review.
Before the Mako fix, memory passed 26 histories and 147 steps.
Durable Mako passed 26 histories and 147 steps. Each violated
`output.linearizable` on both stages, including via the C client.

After `d7973652e`, memory passed 30 histories and 155 steps and durable
Mako passed 30 histories and 155 steps. Both returned 3 pending the
independent action-pair review. Three focused Rust tests, formatting
and Clippy passed. The contract requires rejection without specifying
a numeric code or message for this read concern.

### CRUD command options

Spec `b787ac4e1c3c27ee` adds statement-local failures, order and counts
for independent updates and deletes, delete expression bindings,
comments, explicit unbounded times and read hints. All 214 offline
tests passed. Memory passed 12 histories and 53 steps. Durable Mako
passed 12 and 53. The independent MongoDB 8.0.38 check passed 12 and
53. There are now 172 raw option paths with a witness. A witness
does not imply all argument combinations, timing or error codes.

At `ba04ea1ff2595896`, five live C histories combine hints, command
variables and comments across the update, replacement and delete
helpers. The 216 offline tests passed. Of 182 selected examples,
154 have checked assertions and 28 are for other versions. The 13
new applicable cases check started fields, application result fields
and final documents. Memory passed 17 histories and 78 steps, durable
Mako passed 17 and 78, and the independent 8.0.38 check passed 17
and 78.

### Index enumeration and visibility

Spec `26c8d223b884ca05` adds unordered multi-page index listing, early
cancellation, creation of hidden unique indexes, subsequent visibility
changes, one-member commit quorum and catalog options. The 222 offline
tests passed. Memory passed seven histories and 57 steps. Durable
Mako passed eight histories and 71 steps with a restart. The independent
8.0.38 check passed eight histories and 71 steps. The ledger records
185 witnessed option paths.

Spec `fcc1cd51ceaafe4a` covers ten additional C functions for database,
collection and index enumeration, presence, key naming, creation and
removal. The index documents must omit the old `ns` field. The cursor
still names the namespace. Memory passed ten histories and 83 steps.
Durable Mako passed eleven and 97. The independent MongoDB 8.0.38
check passed eleven and 97.

### Partial indexes and TTL metadata

At `163cfb89d21b2267` all 252 offline tests passed. The source check
verified 681 documents and the C driver. Memory passed ten histories
and 79 steps. Durable Mako passed twelve histories and 108 steps. The
independent MongoDB 8.0.38 check passed twelve histories and 108 steps.
Coverage includes filtered build conflicts, writes entering and leaving
the unique subset, TTL conversion and replacement, C catalog calls and
two restart histories. The TTL checks use only ineligible documents.

### Standard views

The first source check at `70175e38a2185596` exposed two questions.
The no-limit prediction failed in two histories, and the natural sort
prediction failed once. Preserve both predicates independently in
isolated cases. Neither observation determines a Mako implementation
change. Run `--suite views --case views_unbounded` or
`--suite views --case views_natural` on a single target.

**Open source review for `view.single_accept`.** The [7.3 behavior
note](https://www.mongodb.com/docs/v8.0/reference/command/find/#find-cursor-behavior-on-views)
says that a view find with `singleBatch` true and batch size one must
not leave an open cursor. The prediction that it must also succeed
without a limit did not validate on 8.0.38. The mandatory predicate
forbids a cursor on rejection and requires the first row and id zero
on success. With an explicit limit of one, require success both with
batch size one and with the [findOne command shape](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/crud/crud.md#L927-L938).

**Open source review for `view.natural`.** The [views extract](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/includes/extracts-views.yaml#L1-L3)
prohibits a natural sort. The [published restrictions](https://www.mongodb.com/docs/v8.0/reference/limits/#views)
omit this extract. The specific rejection prediction did not validate
on 8.0.38. Preserve it under review and require complete membership
with no assumed ordering on a successful read.

At `b19818db90e3a73c` all 234 offline tests passed. Re-extraction
verified 673 documents and the pinned C driver. Memory passed nine
histories and 123 steps. Durable Mako passed ten histories and 148
steps. The independent MongoDB 8.0.38 run passed ten histories and 148
steps. Each returned 3 for the two open view reviews. These histories
include view chains, current source reads, definition changes, blocked
outputs, collation, arrays, C handle and error results, and restart.
After consolidating the driver creation helper, each target also passed
the six tailable cursor histories and 118 steps.

### Array expansion and facets

Spec `a6054c15a0e929df` passed 239 offline tests. The memory, durable
and independent MongoDB 8.0.38 runs each passed eight histories and
39 steps. They exercise position types, nested paths, null preservation,
branch isolation, variable scope, rejected nested stages, cursor
continuations and real C client iteration.

### Lookup, union and inline sources

At `b3a9dec1eff90e73` the offline gate passed 245 tests and the source
check verified 677 documents and libmongoc. Each of the memory, durable
and independent MongoDB 8.0.38 runs passed eight histories and 53 steps.
These include C database and collection pipelines, nested variable
scope, duplicate retention, source selection errors and readbacks.

### Fixed and automatic buckets

Spec `7afb290b82a934b1` adds eight histories for interval assignment,
explicit folds, invalid configurations, four preferred edge examples
and C cursor use. The source gate and 328 offline tests passed. The
memory, durable and independent MongoDB 8.0.38 runs each passed 52
steps. Uneven automatic cuts, ties crossing a cut and general preferred
series generation remain outside this model.

### Ordered array expressions

Spec `903d23256ea8cc73` adds 14 array expressions, seven failure
rules and C aggregation cases with batching. All 337 offline tests
and pinned source verification passed. Memory, durable and independent
MongoDB 8.0.38 each passed seven histories and 42 steps.

Spec `8b66a4cfeaebe1d6` extends that suite through five set
expressions, five boolean expressions and an additional C cursor.
The source gate verified 842 documents and libmongoc 2.6.1. All
341 offline tests passed. Memory, durable and independent MongoDB
8.0.38 each passed ten histories and 51 steps.

### Object expressions and type checks

Spec `b9c3158a07f9bba7` has 730 mandatory rules. The source gate
verified 844 documents and libmongoc 2.6.1. All 347 offline checks
passed. Independent MongoDB 8.0.38 validation passed eight of 11
object histories and 36 of 46 steps. `object.missing_input` failed
in both dynamic and constant lookup histories. `object.read_type`
failed in the scalar input history. Seven later steps were skipped.
Retain both explicit [8.0 obligations](https://www.mongodb.com/docs/v8.0/reference/operator/aggregation/getField/#behavior)
under mandatory review. The initial Mako memory run failed these
rules. Inspection found that missing input bypassed the null branch
and a non-object input reached the ordinary key lookup.

After `1060954e6`, Mako memory and durable each passed all 11
histories and 46 steps with exit status 3. Both reviews remain
open. The implementation uses TypeMismatch for the scalar error.
The specification leaves the numeric code open. A focused Rust
test, formatting and crate Clippy passed.

### Numeric expressions

Spec `698c1c08f7d2f23e` covers 16 arithmetic operators. All 354 offline
tests passed and the source gate verified 851 documents and libmongoc.
Independent 8.0.38 validation passed 11 of 16 numeric histories and
43 of 56 steps. Five failures concern `numeric.precision` and eight
later steps were skipped. The two neighboring valid precision controls
passed. The pinned and published 8.0 manuals specify exclusive bounds.
Keep both endpoint rejections mandatory pending further evidence.
The pre-change memory check failed the precision rule. Both evaluation
paths in Mako used inclusive bounds.

After `dcfd5bb89`, memory and durable each passed 16 histories
and 56 steps. Both returned status 3 for the precision source review.
A focused Rust check exercised both execution paths using integer,
long and double precision arguments. Crate formatting and Clippy passed.

### Window frames and rankings

Spec `ac533adc6e862d98` covers 13 window functions and seven invalid
configurations. The source gate verified 882 documents and libmongoc,
and 363 offline tests passed. The initial focused run selected cursor
histories through a reused local name. Discard that run. After fixing
selection, memory, durable and independent MongoDB 8.0.38 each passed
six window histories and 40 steps. Offline checks now reconcile each
focused suite with the full plan and verify exact membership of seven
aggregation families. No Mako change was needed.

### Ordered and ranked selections

Spec `795d10d70b79e503` separates six array expressions, eight window
functions and six additional group accumulators. It includes independent
selection and frame orders, tied values with a unique secondary key,
duplicate extrema, nulls, missing values and twelve invalid operands.
All 366 offline tests passed. The source gate verified 883 documents.

The independent MongoDB 8.0.38 run passed 12 of 14 histories and
77 of 81 steps. Two `selection.empty` assertions failed, with two later
steps skipped. Both expression manuals explicitly require null in the
[empty array case](interface.md#selecting-values-from-arrays-groups-and-windows).
Keep this rule mandatory and under review. Mako memory failed this
rule before implementation. Checks on null inputs, missing operands
and nonempty arrays passed.

After `b0c4bb5a8`, memory and durable each passed all 14 histories
and 81 steps, with status 3 for the open source review. The focused
Rust test also checks the difference between empty end selection and
an out-of-bounds indexed read. Formatting and Clippy passed.

### Generated write times and empty updates

Spec `4deb28478c140f26` models default, explicit and nested time
assignments over matched documents and upserts. Seven new offline
tests include reversed time bounds, changed postimages, type errors,
extra oplog entries and independent names for generated fields.
The one-voter case checks all 15 empty update operands documented by
the [shared rules](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/includes/extracts-update-operations.yaml).
Memory passed 63 steps in 10 scheduled histories in 0.279 s. Independent
MongoDB 8.0.38 validation passed 63 steps in 2.951 s. Both returned 0.
Durable passed this family in the full checkpoint. Every indexed update
operator page now has a citation. None is considered exhausted.

### Bitwise predicates and expressions

Spec `cb79d7e7a1f02ba6` adds 17 histories and 116 steps. The offline
gate passed 430 tests. Re-extraction verified 917 documents and
libmongoc. Memory passed 116 steps in 0.331 s, durable passed 116 in
0.418 s and the independent 8.0.38 check passed 116 in 1.094 s. All
returned 0. No production change was necessary. The cases include
bit 200, signed and binary extension, type preservation, C filters and
write effects. Empty masks and array traversal remain outside this slice.

### UTF-8 and BSON lengths

Spec `e012410e06aa5995` covers nine operators with wire and C cases.
All 497 offline tests passed. Re-extraction verified 1,001 documents
and libmongoc. Checks distinguish byte offsets, code point offsets,
invalid byte boundaries, ASCII legacy substrings and nested BSON sizes.
Mako `f26e8bbea` preserves the legacy operator, returns an empty
substring for a negative legacy start and requires typed string inputs.
Both folded and document-dependent cases passed the focused Rust test,
formatting and Clippy. Error code 14 is a local choice.

Memory passed 20 histories and 77 steps in 0.271 s. Durable passed
20 histories and 77 steps in 0.240 s. Both returned 3. The independent
8.0.38 check passed 17 histories and 71 steps in 1.124 s and returned
1. Three assertions failed and three later steps were skipped. The
legacy negative start and numeric inputs to the two typed substring
operators remain under mandatory review. Separately, the negative index
example for `$indexOfBytes` conflicts with its documented error rule.
All three questions remain open.

### String transformations

Spec `50fceb4b7a18bead` covers ten operators and 25 histories, including
a pipeline update, a collated collection, monitored C cursors, ASCII
length boundaries and a multibyte trim probe. All 504 offline tests
passed. Re-extraction verified 1,004 documents and libmongoc. Mako
`39cb16f3c` rejects explicit null split operands. The focused Rust
test covered constants and fields. Formatting and Clippy passed.

Memory passed all 87 steps in 0.369 s and durable passed them in
0.336 s. Both returned 3. The independent 8.0.38 check passed 23
histories and 83 steps in 1.174 s and returned 1. Two explicit null
split assertions failed and two reads were skipped. Retain the
documented two-string requirement under mandatory review. The separate
multibyte probe did not validate the character interpretation of the
trim length limit. That unit question remains unresolved.

### Bounded regex patterns

Spec `c9ab5e5b22374750` adds BSON regular expressions, predicates,
ordered captures, dynamic flags, option conflicts and whole-word
replacement. It passed 512 offline tests and re-extraction of 1,008
documents plus the driver. Mako `95e55a1b0` reuses the expression
regex compiler for the first replacement. Constant patterns compile
during optimization. Conditional patterns evaluate per row. The
focused Rust test, formatting and Clippy passed.

Memory passed 16 histories and 63 steps in 0.253 s. Durable passed
them in 0.282 s. Both returned 3. The independent 8.0.38 check passed
14 histories and 59 steps in 1.099 s and returned 1. The two
whole-word replacement assertions failed and two later steps were
skipped. The manual explicitly allows a pattern in `$replaceOne`.
Keep that requirement under review. The fast memory gate from this
commit passed 863 histories and 6,862 steps in 48.566 s, returning 3.
That gate excludes recovery and selected timed cases.

### Decimal128 transport and storage

Spec `b66856f534dd21ce` passed all 518 offline tests. Re-extraction
verified 1,011 documents and libmongoc, including 606 valid Decimal128
vectors, 319 alternate text forms and 131 invalid strings. Memory
passed seven steps in two histories in 0.190 s. Durable passed eleven
steps in three histories in 0.115 s and the independent 8.0.38 check
passed eleven in 2.131 s. All returned 0. The persistent profiles
include an interrupted process and a journaled read after restart.
No Mako change was needed for these representations.

### Scalar conversions

Spec `7cda87db4c93b49d` covers seven conversion shorthands, named and
numeric identifiers, per-document targets, null and error fallbacks,
and a pipeline update. All 525 offline tests passed. Re-extraction
verified 1,011 documents and libmongoc. Mako `955b008d0` checks the
range of a double after truncating toward zero. Formatting, Clippy and
the focused Rust test passed, including nonfinite rejection.

Memory passed 34 histories and 141 steps in 0.456 s. Durable passed
them in 0.489 s. Both returned 3. The independent 8.0.38 check passed
31 histories and 135 steps in 1.183 s and returned 1. Both endpoint
fractions and the guarded double conversion failed. Three subsequent
steps were skipped. Preserve the requirement to check the truncated
value under mandatory review. Decimal boundary checks passed.

### Binary formats and UUIDs

Spec `7d1358aa59cb24f4` passed all 530 offline tests. Re-extraction
verified 1,012 documents and libmongoc. Mako `b57190c41` validates
the requested subtype before preserving an existing binary value.
Two focused Rust tests, formatting and Clippy passed.

Memory passed 26 histories and 86 steps in 0.251 s. Durable passed
them in 0.308 s. Both returned 3. The independent 8.0.38 check passed
24 histories and 82 steps in 1.113 s and returned 1. Two assertions
about retaining the original binary subtype failed and two subsequent
steps were skipped. Keep the version-specific rule under review. The
question about null input to the UUID shorthand is separate.

### Calendar fields and timestamp boundaries

Spec `424d63e2627a6902` passed 536 offline tests. Re-extraction
verified 1,018 documents and libmongoc, including all four libbson
ObjectId timestamp examples. An independent calendar calculation
checked all 146,097 days of 1800 through 2199 against the Python
standard library. The component rules require exact integers. Only
the logical timestamp operators specify a long. Mako `845cfc6a0`
uses the unsigned BSON timestamp for conversion and extraction.
The focused Rust test, formatting and Clippy passed.

Memory passed 18 histories and 76 steps in 0.359 s. Durable passed
them in 0.303 s. Both returned 3. Independent 8.0.38 validation
passed 13 histories and 67 steps in 2.155 s and returned 1.
Four raw assertions and one C cursor assertion failed for ObjectIds
in 2038 and 2106. Four later steps were skipped. Both unsigned
requirements remain under review.

### Date construction, parts and text

Spec `a9283d1f2b44e748` passed 542 offline tests. The source audit
verified 1,023 documents and libmongoc. It now follows the example
link in the manual, checks the original referencing directives and
pins the linked inputs and outputs. Mako `5c64f6cb7` uses unsigned
ObjectId timestamps in formatted dates. The focused Rust test,
formatting and Clippy passed.

Memory passed 22 histories and 84 steps in 0.373 s. Durable passed
them in 0.408 s. Both returned 3. Independent 8.0.38 validation
passed 20 histories and 80 steps in 1.196 s and returned 1. The
two unsigned ObjectId checks failed for parts and formatting. Two
later steps were skipped. Both use the existing open rule
`calendar.unsigned`.

### Date displacement and boundary counts

Spec `7b05dae977c602d9` passed 549 offline tests. Re-extraction
verified 1,025 documents and libmongoc. Mako `e7dc4e2df` shares one
conversion for calendar operands. Rust retains a nonnegative fraction
when passing whole seconds to the timezone library. Formatting, Clippy,
the expression test and the calendar test passed. The latter includes
the signed 64-bit limits as implementation checks.

Memory passed 30 histories and 110 steps in 0.491 s. Durable passed
them in 0.571 s. Both returned 3. Independent 8.0.38 validation
passed 21 histories and 91 steps in 1.255 s and returned 1. Four
ObjectId checks and five negative-date checks failed. Ten later steps
were skipped. Keep the original signed millisecond interpretation
under review for the raw and C cases, including zero displacement.

### Numeric reductions and standard deviations

Spec `1793e760fb2208ea` passed 553 offline tests. Re-extraction
verified 1,027 documents and libmongoc. The histories cover six
expression operators and both population and sample deviations
in groups and windows. Mako `ef464f05a` uses BSON double zero for
a single observation in a moving frame. The Rust insertion and
removal test, formatting and Clippy passed.

Memory passed 15 histories and 41 steps in 0.253 s. Durable passed
them in 0.305 s. Both returned 3. Independent 8.0.38 validation
passed 13 histories and 38 steps in 1.151 s and returned 1. The
raw and monitored cursor checks failed the explicit double type
for a singleton in a bounded frame. One later step was skipped.
Preserve this type requirement pending source clarification.

### Paired observations and ordered series

Spec `c2c0adb399446d83` passed 559 offline tests. Re-extraction
verified 1,032 documents and libmongoc. The initial exact-ratio
calculation missed rounding in hourly derivatives. The manual's third
published speed distinguishes division by milliseconds followed by
unit scaling from scaling the denominator first. Source extraction
now checks all three worked rates and the model follows their order
of operations. No production change was needed.

Memory passed 19 histories and 58 steps in 0.345 s. Durable passed
them in 0.373 s. Independent 8.0.38 validation passed them in 1.173 s.
Each returned 3. The separate null prediction for one population
covariance observation was unsatisfied in each run. Keep the conflict
between the shared note and worked example open.

### Missing fields and missing coordinates

Spec `429f16341a9b3012` passed 566 offline tests. Re-extraction
verified 1,036 documents and libmongoc. Mako `ed4a9ec48` rejects
missing method order and empty field instructions. The local parser
uses 40414 for absent sortBy and 6050200 for an empty instruction.
Neither error number has conformance credit. The full-range generator
keeps the first real position pending during prefix generation.
Two focused Rust tests, formatting and Clippy passed.

Memory passed 23 histories and 89 steps in 0.465 s. Durable passed
them in 0.449 s. Both returned 3. The independent 8.0.38 check
passed 17 histories and 78 steps in 1.202 s and returned 1. Missing
carry-forward order, an empty field instruction and four checks of
previously occupied positions failed. Five later steps were skipped.
All four rules including the C cursor remain under source review.

### Medians and percentiles

Spec `aace596487f9a8a9` checks the requested order and repetitions,
method and probability validation, odd-sample medians, exact quartile
positions and constant approximate groups. Re-extraction verified
1,049 documents and five paired score examples. All 571 offline tests
passed. `4c15da850` gives empty numeric summaries neutral extrema
during flush and merge. The two targeted Rust tests, formatting and
Clippy passed.

Each Mako profile passed 13/13 histories and 56/56 steps with mandatory
review. Independent 8.0.38 validation passed 10/13 histories and 51/56
steps. Three checks failed for the upper percentile of a zero or
negative constant group, including a monitored C cursor. Two subsequent
steps were skipped. Keep `quantile.maximum` and `client.quantile_maximum`
under review. The manual allows approximation but gives no error bound
for nonconstant groups. No such bound is inferred from server output.

### Recursive joins

Spec `2238ec6d7be57e66` covers `$graphLookup` over two collections
and within one collection. It includes cyclic paths, array roots and
edges, zero and bounded depth, query pruning, invalid limits and a
monitored C cursor across pages. All 574 offline tests passed. Memory,
durable and independent 8.0.38 runs each passed 5/5 histories and 37/37
steps. Traversal order is unconstrained. Dotted paths, spills, sharded
transactions and collation remain open.

### Recursive redaction

Spec `d207e589b32a74aa` checks fixed root context, local relative
paths, tag membership, arrays, invalid decisions and the effect of
skipping descendants. All 579 offline tests passed. The memory,
durable and independent 8.0.38 runs each passed 7/7 histories and
29/29 steps, including monitored aggregate calls with command
variables and a batched cursor.

### Random selection

Spec `c04c13ff7d74aed6` checks size, uniqueness and membership of
samples and both probability endpoints on filtered populations. The
offline tests enumerate all draws of three from five and all subsets
of four inputs at three rates. All 582 offline tests passed.
`ef0aa5f95` enforces positive integral sizes and evaluates a top-level
`$match` sample rate through the documented random expression.
Five targeted Rust tests, formatting and Clippy passed. Error numbers
are local choices. Nested rate predicates and distribution quality
remain open.

Memory and durable each passed 8/8 histories and 33/33 steps with
mandatory review. Independent 8.0.38 validation passed 6/8 histories
and 29/33 steps. The zero and fractional size rejections failed and
two later checks were skipped. Keep both published constraints under
review.

### Trigonometric and hyperbolic functions

Spec `aa73243e0cf8f241` covers 15 operators at exact anchors and
explicitly rounded values. It includes signed infinities, NaN, null
precedence, invalid domains, arity assumptions and quadrant selection.
The [inverse hyperbolic cosine page](https://www.mongodb.com/docs/v8.0/reference/operator/aggregation/acosh/)
has conflicting lower bounds in its syntax and behavior text. Use one
as stated by the operand constraint and reject zero as illustrated by
its example. The checker compares NaN by class and requires BSON doubles
for all finite nondecimal angle results. All 585 offline checks passed.
Memory, durable and independent 8.0.38 runs each passed 12/12 histories
and 61/61 steps. General unrounded accuracy and decimals remain open.

### JSON Schema

Spec `0c01236f49002677` verifies 1,055 documents and the C driver.
All 593 offline checks passed. Extraction identifies 29 supported
keywords and six named omissions. The histories include each keyword
and omission. The model leaves full regex syntax, error tree details,
nested enum equality and decimal constraints open.

Memory passed 13/13 histories and 115/115 steps. Durable and the
independent 8.0.38 check each passed 14/14 histories and 133/133
steps. The checks include failed declarations, matching and negated
reads, bulk remediation, strict and moderate validation, repair,
bypass, atomic C errors and recovery of a moderate validator.

### Text index queries and score order

Spec `d6587513e3228eef` covers a single text key, simple language and
sensitivity controls, current index contents and visible score order.
All 597 offline checks passed. `2f284aa82` enforces the aggregation
restriction on text inside a disjunction before optimization. The
ordinary find rule allows a separately indexed alternate branch.
The focused Rust test, formatting and Clippy passed.

Memory passed 8/8 histories and 65/65 steps. Durable passed 9/9 and
78/78 including restart. Both require source review. The independent
8.0.38 check passed 8/9 histories and 77/78 steps. It accepted an
aggregation disjunction with an indexed alternate. Retain the
documented restriction as `fulltext.aggregation_or` pending review.
The error code is a local choice.

### Planar and spherical regions

Rules `a688d4c5d`, `1c21448a6` and `2bf075795` cover single points in
flat shapes, spherical caps and convex polygonal regions. Verify membership
before and after index creation, a hole, a disjoint union, longitude
wrapping, failed builds, option listings and recovery. The mixed tests
isolate each documented exclusion of a GeoJSON point. Mako `3394dd415`
respects planar exclusions, carries granularity through catalog, S2
coverage and ancestor scans, and bounds expansion during refinement.

Contract `1cf250d655cbc92f` passed 603 offline tests. The source check
verified 1,091 documents and libmongoc 2.6.1. Three focused Rust tests,
formatting and Clippy passed. Memory completed 12/12 histories and 81/81
steps. Durable completed 13/13 and 104/104. Both return status 3 for source
review. Independent 8.0.38 completed 10/13 and 101/104. Each of
`geo.exclude_box`, `geo.exclude_center` and `geo.exclude_polygon` saw an
extra point. Keep all three manual exclusions mandatory. The region model
leaves boundaries, large and nonconvex shapes, stored lines and areas,
compound indexes and mixed coordinate representations inside one object
open.

### Proximity and units

Contract `d7b407b65` selects distinct-distance points with flat or
spherical geometry. It checks the two find predicates, the first-stage
requirement for `$geoNear`, index selection, distance units and bounds,
location output, query filters, sorting, pagination and command errors.
Both the raw protocol and libmongoc exercise multiple batches. See
[the interval definition](interface.md#proximity-and-measured-distances)
for the explicit rounding assumptions.

All 609 offline tests passed for `8ac0341e0533860e`. Memory completed
18/18 histories and 86/86 steps. Durable completed 19/19 and 102/102
with restart. Independent 8.0.38 completed 19/19 and 102/102. No new
source review was needed for these cases. Flat legacy distance bounds,
ties, time series and nonpoint distance calculations remain open.

### Reciprocal rank fusion

Contract `670fcb8d40caa79a` from `5341fd84c` and `5ef7460d4`
evaluates a bounded set of sorted local selections with overlapping
identifiers, default and explicit weights, pagination, score projection
and optional metadata. Exact fractions implement the manual's example.
All 619 offline tests and source verification of 1,095 documents and
libmongoc 2.6.1 passed. Mako `ad45d8165` reuses the independent branch
executor and preserves metadata in cursor storage. Three targeted Rust
tests, formatting and Clippy passed.

Memory and durable each passed 11/11 histories and 40/40 steps with
status 3. The independent 8.0.38 check completed 1/11 and 20/40.
A deployment feature gate prevented validation of eight wire and two
C success cases and skipped ten subsequent steps. Keep `fusion.stage`
and `client.fusion` under mandatory review. Rejections on malformed
pipelines do not prove the gate allowed parsing. The local stage does
not cover hosted search, full explain expansion, tied input ranks
or external storage for the combination step.

### Hosted search-index boundary

Contract `c437884b5279da3d` at `ca498bef8` extracts 13 applicable
examples from six pinned C driver unified test files. Nine distinct
commands include plural creation with or without models, ordinary and
vector definitions, named updates and drops, and listing with optional
name and batch size. Every request has an example explicitly requiring
the Atlas error. Each replica wire case preserves the collection and
ordinary index list. The C cases check command events, failed replies
or cursor errors. Generic collection calls carry the requested commands.

The gate passed 622 offline checks and verified 1,095 documents and
libmongoc 2.6.1. Each focused run passed the replica setup and 18
histories, 67/67 steps, with status 0 on memory, durable and independent
8.0.38. This moves three command pages to rejection only. Hosted index
lifecycle and query execution remain untested.

### Hashed index keys

Spec `25786a93fcf8735c` verifies the published int64 string example,
both ordinary and collated pipelines, and equal keys for the four
documented numeric inputs. A typed binding expresses equality within
one reply. It makes no prediction for arbitrary keys. Four histories
and eight steps passed separately on memory, durable and 8.0.38,
including a libmongoc cursor. An initial run reused the input collection
across histories and stopped at a duplicate seed. Commit `0e14ebbe2`
separated their namespaces and added an offline regression. All 646
offline tests passed and extraction covered 1,125 documents.

### JavaScript values, predicates and accumulators

Contracts `984034286`, `7a3d0c016` and `d6820333b` cover BSON Code
with and without scope, string and Code predicates, function bodies
and group, bucket and automatic bucket accumulators. The arithmetic
model recognizes a finite set of functions and never runs a script.
It checks numeric results independent of BSON number width. The two
manual movie examples give slightly different digits for each of
four groups. Extraction retains both verbatim numbers in the inventory.
Executable means use exact binary fractions and check reversed inputs.

The manual's `initArgs` example uses a document key with a named
field. That case requires per-group weights. The original scalar-key
extrapolation failed the independent check. The prediction remains
under separate review as `script.scalar_init`. The required checks
enforce group identities, sums and a consistent resolution of the
field across both input orders.

Mako `4590da2f9` enforces constant initializers in automatic buckets
after optimizing expressions. Two focused Rust tests, formatting and
Clippy passed. Spec `19f98ef28ccbfe87` passed 656 offline tests.
Re-extraction verified 1,137 documents and libmongoc 2.6.1. Each
independent run passed all 31 histories and 88 mandatory steps with
status 3 for the scalar-key question. Actual merge scheduling, general
scripting semantics, disabled execution and deprecation logs remain
open at this checkpoint.

### Map-reduce and disabled scripting

Spec `e103c95a044ae701` covers all 16 published field rows of
`mapReduce` with bounded examples. Command success is separate from
output state and the two C histories check successful calls only.
All 661 offline tests passed. Memory passed 16 histories and 71
steps. Durable Mako and independent 8.0.38 each passed 17 histories
and 77 steps, including the flush and reopen of reduced values.
Cross-database merge, rejection of scoped code, destination
validation and bypass have explicit checks. Replica restrictions,
causal sessions, permissions and the upstream failpoint case remain
open. No command has complete option semantics.

Under `753579f0050874d9`, a separate standalone with `--noscripting`
checks four disabled execution paths, storage of Code and failed
replacement of a populated destination. Each target passed all seven
histories and 25 steps. The offline gate passed 663 tests. Re-extraction
verified 1,137 documents and libmongoc 2.6.1. No Mako change was
needed for these two slices.

### Hosted query stages

The self-managed `search-stages` suite in `5c3edf0d1` uses a replica
without an Atlas Search index or hosted search service. Spec
`a96a4590b87ea8ff` requires rejection of `$search`, `$searchMeta`
and `$vectorSearch`, cursor errors on the three C calls and continued
ordinary reads. Four nested examples cover excluded placements.
These rejections do not isolate placement error priority. All three
runs passed the bootstrap and ten histories, 34 steps per run.
All 670 offline tests passed and extraction verified 1,140 documents
and libmongoc 2.6.1. Scoring, metadata, vector results and hosted
index behavior have no success evidence.

## 4. Sessions and deployments

### Single config shard

Spec `12faeae7999a8de2` introduced independent router and member
listeners. The durable server passed the 60 steps. Commit `f89cac2b6`
exposes the test-only config store and the production router listener
to memory, which also passed all 60 steps. Formatting and Clippy passed.
The first 8.0.38 run ended without a report. Its router exceeded the
15 s shutdown limit, the same duration as the
[default quiesce period](https://www.mongodb.com/docs/v8.0/reference/parameters/#mongodb-parameter-param.mongosShutdownTimeoutMillisForSignaledShutdown).
Use 250 ms on that private router and retain the verdict on teardown
errors. A C stream decoding failure now identifies the affected call.

Spec `64e7be7bc334ed7b` isolates the C map request in its own history.
All 439 offline tests passed. The source gate verified 929 documents
and libmongoc. Memory and durable each passed all 12 histories and 60
steps, in 0.351 s and 0.239 s respectively. Both returned 3. MongoDB
8.0.38 validation passed 10 histories and 58 steps in 3.634 s. No step
was skipped. The strict decoder rejected duplicate `config` keys in
the raw and C map checks. The [document rules](https://www.mongodb.com/docs/v8.0/core/document/#field-names)
require unique field names. The [getShardMap example](https://www.mongodb.com/docs/v8.0/reference/command/getShardMap/)
has separate servers. Whether the dual role warrants an exception is
unresolved. Keep `route.map` and `client.router_map` mandatory. No
duplicate is discarded or used as expected output.

### Single-shard placement and balancing

Spec `0b7d45a24d8a07ca` exposed missing routed statistics and a chunk
size type error. An independent source audit flagged five assertions.
[Shard-key prerequisites](https://www.mongodb.com/docs/v8.0/reference/command/shardCollection/)
place automatic index creation before sharding. They leave its
ordering relative to presplit validation and rollback unclear. Spec
`674f5d6803d8d151` retains the original unchanged-catalog prediction
as `placement.rollback`. The mandatory clauses allow only the two
documented operations, validation and optional prior creation of the
requested index. The catalog must remain consistent across the retry.
[Balancer status](https://www.mongodb.com/docs/v8.0/reference/command/balancerCollectionStatus/)
explicitly requires an integer and illustrates a Long. Preserve that
requirement as `placement.compliant` and `client.chunk_size` under
mandatory review.

Commit `148675765` counts records and uncompressed bytes in a single
config-shard snapshot and implements the routed statistics and size
requirements. Spec `879acd568d2535be` adds exact BSON sums and independent
balancing and migration permissions. Commit `03cfb669d` honors both
switches when selecting a new round. A focused storage test verified
that a previously planned change cannot bypass a subsequent block.
Formatting and Clippy passed. All 450 offline tests passed and the
source gate verified 937 documents and libmongoc 2.6.1.

Memory passed 28 histories and 210 mandatory steps in 1.252 s.
Durable passed 28 and 210 in 1.155 s. Both returned 3. Independent
8.0.38 validation passed 25 histories and 180 steps in 15.876 s.
Three size-type failures left 27 subsequent steps unexecuted. The
separate rollback hypothesis failed three observations. No distribution
between different owners, in-flight migration or anomalous metadata
is established.

### Zone and chunk ranges

Spec `87b9667ec792df2b` introduced 12 routed histories. The field
ledger preserves the `zone` string label and recognizes an explicit
[null removal](https://www.mongodb.com/docs/v8.0/reference/command/updateZoneKeyRange/)
from the syntax and description. Seven new offline tests cover interval
membership, index bounds, retained cuts, command selection and isolation.
Spec `19b686d02f45372a` adds an eighth and keeps `chunk.clear_hashed`
under mandatory review. The [hashed selector instructions](https://www.mongodb.com/docs/v8.0/reference/command/clearJumboFlag/)
forbid `find` but leave the server enforcement mechanism unspecified.
Commit `82b67d913` rejects it with InvalidOptions before lookup. The
specific code is a local choice.

The source gate verified 943 documents and libmongoc. All 458 offline
tests passed. Formatting and Clippy passed. With 12 isolated setups,
memory passed all 24 histories and 261 steps in 1.72 s and durable
passed all 24 and 261 in 1.401 s. Both returned 3. The independent
8.0.38 check passed 23 histories and 258 steps in 32.596 s. The
hashed prohibition failed and two later steps were skipped. Positive
jumbo clearing, zone relocation and migration history remain open.

### Shard key refinement

Spec `088f2f70276d786c` checks ordered compound keys, filtered and
missing candidates, prefix changes, hidden and dropped indexes, unique
index restrictions and the [hashed-index exception](https://www.mongodb.com/docs/v8.0/core/sharding-shard-key-indexes/).
The source gate verified 981 documents and libmongoc. All 464 offline
tests passed. On the refinement suite each target passed 15 histories
and 185 steps with status 0. Memory took 0.887 s, durable 1.138 s and
the independent 8.0.38 check 10.697 s. No production change was needed.
With the stronger index cursor checks, the placement suite passed
all 210 mandatory steps on memory and durable and retained the three
registered size-type failures in the independent check.

### Key replacement and removal

Spec `42dba2128bc84073` introduced automatic resharding, concurrent
writes, early commit, abort and same-key redistribution. The first
focused memory run timed out waiting for the active operation.
An exploratory run of the old binary was interrupted and has no
evidentiary weight. Commit `b5142ba8f` exposes live single-owner
coordinator state to authorized router observers. It requires explicit
simple collation when the collection has a non-simple default. The
error code is a local choice. The unit check covers publication,
restoration, cancellation and completion. Both Mako targets passed
all 20 redistribution histories and 221 steps after the change.
The three long cases ran in separate deployments. Memory took
300.281 s and durable storage 300.209 s.

Spec `b05af77d61662464` also tests the key removal clock and
[cancellation](https://www.mongodb.com/docs/v8.0/tutorial/stop-unsharding-collection/)
using the private router's active command. An aborted removal must
preserve the original key and concurrent write. The
[reshard collation rule](https://www.mongodb.com/docs/v8.0/reference/command/reshardCollection/)
failed independent 8.0.38 validation. The
[zone prerequisite](https://www.mongodb.com/docs/v8.0/reference/command/unshardCollection/)
and the passage on automatic zone removal require review even though
the rejection case passed. Both remain mandatory. See the full
checkpoint below. Real multi-owner movement and failover remain open.

### Routing administration

The first `refresh.clean` check failed on both Mako storage targets.
The command reached a handler that assumed there was no sharding
metadata. Spec `823b25b6ce4e0989` adds non-sharded collections and
database scope. Commit `31648b7e7` checks shard activation, the
current election term, complete coverage and pending range deletions
for the current UUID. It leaves deletions to the owner and releases
the snapshot between probes. The storage test checks old and current
identities, activation and remote ownership. The authorization policy
requires the cleanup action. Authenticated sharded deployments and
real orphan removal are still open.

All 489 offline tests passed. Re-extraction verified 999 documents
and libmongoc. On `routing-admin` the three targets each passed all
18 histories and 187 steps with status 0. Memory took 1.216 s,
durable storage 0.946 s and the independent 8.0.38 check 25.427 s.
The field audit now records deliberate type errors separately.
The inventory recognizes the independent administrative label for
[`moveChunk`](https://www.mongodb.com/docs/v8.0/reference/command/moveChunk/).
This brings the total to five internal commands, including one
removed command.

### Stable API and sessions

The Stable API inventory includes 26 command rows, one method, 135
operator or stage rows and six explicit stage exclusions. Standalone
checks cover version selection, missing parameters, strict exclusions,
cursor consistency and rejected writes.

**Open source review for `api.required`.** The
[manual](https://www.mongodb.com/docs/v8.0/reference/stable-api/#stable-api-error-responses)
names `InvalidOptions` for strict or deprecation mode without an API
version. The [error catalog](https://www.mongodb.com/docs/v8.0/reference/error-codes/)
assigns 72 to that name. The independent 8.0.38 check did not validate the
documented identity. Keep this exact predicate under review on four
requests. Rule `api.missing` still requires rejection and the writes
must leave the data unchanged. No server value replaces the documented
identity. Each profile has a source-review verdict on this suite.

Five C histories configure API v1 through the public setter. They cover
explicit and implicit option values, an attempted reconfiguration and
continuations. The audit checks API fields on 47 command events in 35
published definitions across two versioned suites. No result or storage
coverage is inferred from those event checks.

Six concern histories check explicit standalone acknowledgments, writes
without a reply, readback after ordered duplicate errors and C client
validation. The wire checker correlates the next reply before crediting a
send that requested no acknowledgment. All 70 offline checks passed.

The two unsharded read levels have raw witnesses on four commands. The
driver checks inherited and explicit settings, getMore omissions and local
errors. All 72 offline checks passed. Each standalone profile passed its
own nine concern histories with 67 steps.

The one-member replica profile exercises initialization, discovery,
configuration and member status. Each target passed its separate setup
history. All 76 offline checks passed, including rejection of a foreign
host, a malformed election reply and a failed setup.

Three session histories cover start, refresh, end, kill, mismatched
continuations and selective termination. The setup and session cases
passed 39 steps independently on each target. All 80 offline checks passed.

Spec `9b6a42958240fd24` includes three further histories exercising
libmongoc sessions. Each profile passed its own seven setup and session
histories. The 83 offline tests include UUID version and variant checks.
The inventory now has partial witnesses for 32 commands and 17 C calls,
leaving 126 non-removed command pages with no raw witness.

Four transaction histories cover commit and rollback across two collections,
interleaved snapshots, sequential transactions and cursor batches. Each
target passed 64 steps including setup. All 87 offline tests passed.

The conflict slice adds two histories and checks error identity, labels
and post-failure visibility. All 89 offline checks passed. Independent
source validation on MongoDB 8.0.38 passed all 86 transaction steps.
At introduction, `txn.conflict` failed on both Mako profiles. The
second insert into an uncommitted key unexpectedly succeeded. One
memory run also failed the ordinary abort history on its sixth step.

The disjoint writer history interleaves two writers in different existing
collections, checks both commit orders and inserts after a concurrent
outside write. All 90 offline checks passed. Source validation passed
the setup and 31 history steps. At introduction, `txn.disjoint` failed
at step 12 on memory. That commit encountered a spurious conflict.

Mako now claims each written primary key for its pending transaction
(`4e43aeef7`). Independently, the record allocator reserves distinct
generations and publishes the maximum committed sequence. The two fixes
resolve the competing insert and unrelated allocation regressions.
Spec `cfe9740938db3464` passed all 117 transaction steps on each
target and 150 fresh full transaction runs in memory. Sixty-six focused
Rust storage and replica tests passed, including restart and abort.

At this checkpoint 223 mandatory rules have witnesses for parts of 34
commands and 17 C calls. The full memory run passed 1,112 mandatory steps.
Durable Mako passed 1,120. The independent 8.0.38 run passed 1,120.
All three still have the `api.required` source review. The scope excludes
simultaneous writes to secondary unique keys, waiting for an outside writer
and transaction isolation under elections.

Spec `e7f3735220da6e41` adds the C transaction state machine. All
93 offline checks passed. Each target passed its 225 transaction steps,
including setup, statement options, local failures, empty transactions,
repeated commit, state inspection and post-transaction reads. There are
now 22 C API entry points with partial witnesses.

Four raw retry histories exercise effects, original images, ordered
and unordered batches and serverStatus counters. All 97 offline checks
passed. Each target passed 48 retry steps including replica setup.

Spec `67bd393938150d84` adds eligibility and loss of a reply after
successful insert, unordered insert batch, update or delete. Each target
passed ten retry histories with 80 steps. All 100 offline checks passed.
The model now has 239 mandatory rules and partial raw witnesses for
35 commands. There are 123 non-removed commands without raw witnesses.

Spec `255a3f5f02105e42` extends controlled reply loss to reads. All 102
offline checks passed. Each target passed 14 retry histories with 100 steps,
including retryable initial reads, disabled retries and a lost continuation.
The model has 242 mandatory rules. Retry exhaustion, failover and deadlines
remain open.

Spec `c6e14251084ce49b` adds snapshot selection, reads at retained times
across two sessions, conflicting options and the libmongoc snapshot getter.
All 106 offline checks passed. Each target passed seven histories with
90 steps. There are now 252 mandatory rules with 23 partial C entry points.
Future times, expiration and sharded snapshots remain open.

Spec `e53c518cfeca2587` adds causal reads and writes plus public clock
getters and advancement. All 110 offline checks passed. The independent
8.0.38 run passed 11 histories with 160 steps. Initial Mako checks
exposed a gap in `causal.write` for time-only read concerns on writes.
The specification has 262 mandatory rules and 27 partial C entry points.

Mako now admits time-only bounds for insert, update, delete and
findAndModify using the replica's applied position. Both profiles passed
all 47 replica histories and 619 steps at this checkpoint. All 17 focused
Rust replica tests passed, including a deadline that prevents the write.
This leaves multi-member causal ordering and clock advancement under
failover open.

Spec `73851987849884a5` covers the six remaining write commands in the
time-bound list and the explicit-session client bulk call. All 113
offline checks passed. The independent 8.0.38 check passed 18 histories
with 214 steps. Initial Mako checks failed seven histories across
`causal.catalog`, `causal.bulk` and `client.causal_bulk`. There are now
266 mandatory rules and 92 witnessed option paths.

After applying these rules to Mako, all 18 focused Rust replica tests
passed. The complete memory run passed its 1,612 mandatory steps, the
durable run passed 1,620 and independent 8.0.38 validation passed 1,620.
All three retain the `api.required` review and exit with status 3.

Spec `37737ec23a22856d` adds seven raw collection stream histories.
All 118 offline checks passed. Each target passed 100 stream steps,
including setup, data events, read positions and exclusivity. There are
279 mandatory rules, 93 witnessed option paths and 79 cited operator pages.

Spec `41ba74846c63db31` adds three C watch histories including filter,
cache, cleanup and opening failure. Each target passed 11 stream
histories with 143 steps. All 120 offline checks passed. There are
287 mandatory rules and 32 partial C entry points.

Spec `43dd9c3eca13772f` adds C stream recovery after a complete reply
is withheld. All 122 offline checks passed. Each target passed 12 stream
histories with 156 steps. The recovery case also passed in 12 fresh
memory deployments.

Spec `9b46fdb6519d5fe2` adds collection, database and cluster scope
checks and terminal catalog changes. Each target passed 18 stream
histories with 211 steps. All 127 offline checks passed. The field
ledger records the collectionless integer 1 from the aggregate
description alongside its original string label.

Spec `dc43877f43bef078` adds the C database and client watch helpers.
Each target passed 20 stream histories with 237 steps. All 128 offline
checks passed. There are 298 mandatory rules and 34 partial C entry points.

Spec `abe8876634f38ad2` checks private and aborted transactions, event
metadata and resumption within a single commit. All 129 offline checks
passed. Each target passed 22 stream histories with 289 steps. There are
301 mandatory rules.

Spec `0f5d6fc52d546514` adds write-time image capture, collection
settings, delivery after later writes and a required pre-image failure.
All 132 offline checks passed. Each target passed 27 stream histories
with 369 steps. There are 308 mandatory rules and 94 witnessed options.

Spec `9ef6ff0ccb744171` links ten published C image scenarios to
generated histories. All 133 offline checks passed. Each target passed
37 stream histories with 479 steps. There are 312 mandatory rules and
113 published tests with selected assertions audited.

Spec `45504b55e400099a` adds expanded catalog events and collection
identity across index changes and recreation. All 134 offline checks
passed. The complete memory run passed 243 histories with 2,147 mandatory
steps. Durable Mako passed 245 with 2,155 steps. Independent 8.0.38
validation passed 245 with 2,155 steps. Each run returned 3 for the
open `api.required` source review. There are 320 mandatory rules.

Open work includes replicated concerns, causal waits,
session ownership with authentication, transaction failures, broader
change streams, security and deployments with multiple members or a router.

### Replica configuration and primary state

At `ca24ef1a534f2eae` all 269 offline tests and re-extraction of 695
documents and libmongoc passed. Each of the three independent runs
passed 14 topology histories and 71 steps. These include six isolated
deployments. There are four new command witnesses. Only
`replSetReconfig` has success cases in this group of four. The others
check restrictions on a lone primary.

The early model conflated writability with configuration commitment.
The [two conditions for commitment](https://www.mongodb.com/docs/v8.0/reference/command/replSetGetConfig/#output)
also require majority commitment of the prior writes. The revised
model establishes this condition with a majority write in each
configuration. Offline counterexamples reject an absent or mistyped
flag and a false flag once both conditions are established.

### Oplog administration

At `7358d4537f79c7af`, 383 offline tests and source verification
from 897 documents and libmongoc passed. The [oplog suite](interface.md#oplog-notes-and-limits)
includes two provisional source questions. Memory passed 12 histories
and 59 mandatory steps. Durable Mako passed 16 histories and 76 steps.
The 990 MiB probe and both durable persistence probes matched.

The independent MongoDB 8.0.38 check passed all 76 mandatory steps.
The 990 MiB prediction matched, as did persistence after an explicit
flush. The persistence prediction without a flush did not match.
No source interpretation follows from a crash outcome. The suite
returns status 3 until both questions are resolved.

### Cluster parameters

Spec `62e02b1937b6caee` models timeout and image retention settings
on a single primary, including authenticated clients, a private restart
and two standalone controls. All 394 offline tests passed and source
verification covered 904 documents and libmongoc. The wire test verifies
that a two-parameter request sends both fields inside the setter.

Independent 8.0.38 validation passed 13 of 16 scheduled histories and
81 of 85 steps. Both standalone identity checks passed. Both standalone
setter rejections and the two-parameter rejection failed. A subsequent
read did not run. The [setter reference](https://www.mongodb.com/docs/v8.0/reference/command/setClusterParameter/#behavior)
is explicit about both constraints. Keep `cluster.standalone` and
`cluster.single` mandatory and open for review. Before implementation,
the memory target passed 11 of 14 histories and 71 of 75 steps.

Commit `9550755d1` checks arity and the primary term before changing
the catalog. It resolves an existing record before staging its timestamp.
Two focused Rust tests cover rejection without a record and repeated
updates with commit timestamps. Formatting and Clippy passed. Memory
passed all 75 steps across 14 scheduled histories. Durable passed 85
steps across 16 histories including a restart. Both returned status 3.
The checks address catalog behavior. Read timeouts and image expiry
remain separate obligations.

### Read time budgets

Spec `4d88893f701a88f8` adds 17 histories with private deployments,
profiled controls and authenticated C calls. All 402 offline tests
passed. The source gate verified 905 documents and libmongoc. The
independent MongoDB 8.0.38 run passed 34 scheduled histories and all
277 mandatory steps. Before implementation Mako memory passed 30 of
34 histories and 253 steps. Four ordinary authenticated reads failed.

The initial snapshot experiment failed all seven independent expiration
predictions. A timestamp invented beyond the primary's clock does not
establish the [delayed member premise](https://www.mongodb.com/docs/v8.0/reference/read-concern-snapshot/).
Retain `read_limit.wait` as a review, require no successful read of that
snapshot and exercise time limits separately using measured server work.
Four independent predictions in the unauthenticated profile also failed.
The [access control manual](https://www.mongodb.com/docs/v8.0/core/authorization/)
does not settle implicit bypass for an unnamed caller. Preserve
`read_limit.default` under review. Require expiration with the read
role and successful default bypass with the root role in separate
authenticated calls. Both questions prevent a clean verdict.

Mako commit `e3d3b8a39` publishes a cached read limit on successful
configuration commits. It uses the ordinary operation deadline, including
its interruption points. Mako requires an explicit grant to bypass this
limit, so the cluster default also applies when access control is off.
This is a local choice under review. Memory passed 34 histories and 277
steps in 48.2 seconds. Durable passed the same schedule in 46.9 seconds.
Both returned status 3. Four focused Rust tests, crate formatting and
Clippy passed.

### Array projections

Spec `9354a6e32a65ac1c` adds 13 raw histories and one C history for
projecting array members, ordering the matched field, taking slices
and rejecting invalid projections. All 417 offline tests passed and
the source gate re-extracted 908 documents and libmongoc 2.6.1.
Memory passed 14 histories and 69 steps in 0.215 s. Durable passed
all 69 steps in 0.229 s. The independent MongoDB 8.0.38 check passed
all 69 steps in 1.047 s. All returned status 0. No production change
was needed for these obligations. Projection expressions, compound
selection and error details still need review.

### Change stream image expiration

Spec `792c1fdf04b5df93` adds two private histories covering the
retention setting, a real background purge and re-reading the delete.
All 408 offline tests and the source gate passed. Independent MongoDB
8.0.38 validation passed 41 steps in four scheduled histories. The
observed duration does not define a cleanup interval.

Before implementation, memory passed 32 of 41 steps and lacked the
cleanup metrics. Commit `7eb32da6f` publishes per-member counters after
storage commit. A focused Rust test advanced the cleanup clock across
80 images from two collections and checked batch boundaries, byte
totals and `serverStatus` switches. It passed in 0.14 s. Formatting
and Clippy passed. The two memory histories and two private setups
passed all 41 steps in 60.5 s, and durable passed all 41 steps in
60.3 s. Physical allocation, background scheduling guarantees and
multiple members remain open.

The first `fast` memory run on this contract passed 5,330 mandatory
steps in 652 scheduled histories in 39.8 s and returned status 3.
All 409 offline tests passed. This development selection omits the
background wait, the read-limit suite and storage histories.

### User write blocking

Spec `9fee23a05f1baf09` defines six raw histories, six C histories
and their private setups. All 387 offline tests passed. The independent
MongoDB 8.0.38 run passed 21 of 24 histories and 191 of 198 steps.
Three failures concern `block.release` and `client.block_release`.
Four later steps did not run. Repeating the original reason succeeded
in the separate explicit-release cases. The [manual](https://www.mongodb.com/docs/v8.0/reference/command/setUserWriteBlockMode/)
limits the reason conflict to enabling a block and calls the reason
optional. The omitted-reason checks remain mandatory under review.
Before implementation the memory check passed the twelve setups and
140 steps. All twelve write-block histories failed.

Commit `8dc27c059` implements one voter's durable write block, checks
the caller's bypass privilege and rechecks journaled writes at commit.
Memory passed all 198 steps in 24 scheduled histories. Durable passed
the cases in the full checkpoint below. Both have status 3. A local
storage test checks pending batch rollback, reason recovery and
unblocking through two restarts. These are Mako safeguards. The model
still needs transaction and persistence obligations for this command.
Crate formatting and Clippy passed.

### Session selectors

Spec `7093cadf9ed5537b` adds local session inventory and the two
bulk termination commands with empty lists, a binary owner and UUID
selectors. Each history runs on a private member. All 319 offline
tests passed. Independent MongoDB 8.0.38 validation passed 17 of 19
scheduled session histories and 135 of 142 steps. The UUID-only
selector in the [8.0 command table](https://www.mongodb.com/docs/v8.0/reference/command/killAllSessionsByPattern/#syntax)
did not validate on the raw or C paths. Keep both `session.pattern`
and `client.session_pattern` mandatory under review. Five subsequent
steps in the raw history were skipped. Before implementation the Mako
memory check failed both UUID-only rules. The existing parser required
an additional owner in the nested identifier.

Mako commit `dcb4e4b09` resolves an omitted owner using the current
principal. Memory and durable each passed 19 scheduled histories and
142 mandatory steps. Both returned status 3 for the UUID pattern
reviews. A focused unit test verifies isolation for identical UUIDs
with distinct owners. Formatting and crate Clippy passed.

### Global concern defaults

At `b776a7259d2a8e89` all 263 offline tests passed. The source gate
verified 689 documents and libmongoc. Memory, durable and independent
MongoDB 8.0.38 runs each passed ten histories and 72 mandatory steps.
These totals include five fresh replica deployments. Each run exited
with 3 for an unresolved omission requirement. The two new commands
have all six extracted option paths witnessed and remain partial.

**Open source review for `defaults.omission`.** The
[getter documentation](https://www.mongodb.com/docs/v8.0/reference/command/getDefaultRWConcern/#output)
describes missing fields for unconfigured defaults. The
[reset example](https://www.mongodb.com/docs/v8.0/reference/command/setDefaultRWConcern/#unset-global-default-read-and-write-concern)
shows an implicit local value after removing a global default. The
absence prediction failed five independent 8.0.38 checks. Keep the
original absence predicate, require the correct origin, and verify
the documented implicit value when a field is present. The
[C command assembly](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/src/mongoc/mongoc-cmd.c#L765-L799)
also distinguishes direct replica connections from standalone servers.

### Role administration

At `9d97d732a1e56fbe` 276 offline tests passed and the inventory
reproduced from 713 documents and libmongoc. Memory passed six histories
and 68 steps. Durable Mako and the independent 8.0.38 check each passed
seven histories and 82 steps. All ten role management commands have
partial cases covering 30 extracted options. Access control is disabled
in these private deployments. Cache invalidation currently checks command
acceptance and preservation of the role catalog only.

### User administration

At `7da1388a96dcf1a3` all 285 offline tests passed. The source gate
verified 717 documents and libmongoc. Memory passed seven histories
and 78 steps. Durable Mako and independent MongoDB 8.0.38 each passed
eight histories and 92 steps. The seven user commands have partial
cases including all five `usersInfo` selectors and the 33 extracted
option rows. The field table lists `createUser.digestPassword` twice.
The contract checks UUID recovery, local role membership, mechanism
selection and metadata redaction. No authentication or transport
verdict follows from these cases.

### TLS and access control

At `2a3511c5a7f38afe` all 291 offline tests passed, including private
trust, input handling and redaction. The source check verified 727
documents and libmongoc. Memory, durable Mako and independent 8.0.38
each passed two secure histories and 32 steps. The 31 C calls cover
first-user setup, identity, collection permissions and fresh connections
after role grants and revocation. The raw case exercises a verified
TLS connection. The contract has 620 mandatory rules and 63 partially
covered public C functions.

### Authenticated session selection

Spec `a9457433959ddc95` has 811 mandatory rules and 64 C entry
points with partial checks. The session-access suite runs eleven C
histories and eleven two-step secure replica setups. All 370 offline
tests passed. The independent MongoDB 8.0.38 check passed 18 of 22
histories and 347 of 363 steps. Four `client.pattern_survives`
checks failed on an unrelated cursor and twelve later steps were
skipped. Keep the [selector requirements](interface.md#session-ownership)
mandatory. Separate cases omit each privilege, select both owners or
name a user or role in an unrelated database.

The pre-change Mako memory run passed 337 of 363 steps. Four
continuation checks failed and two `client.owner_denied` checks
failed for the account without `impersonate`.

After `63557671c`, memory and durable each passed all 22 histories
and 363 steps, with status 3 for the open review. Two focused Rust
tests, formatting and Clippy passed. The adjacent memory checks
passed 142 session steps and 32 TLS steps. The implementation resolves
direct assignments in one catalog snapshot. It rejects mixed fields
in a single owner pattern with code 72 as a local safeguard. This
choice and the handling of malformed or empty inner lists have no
conformance credit.

### Plan cache and index filters

Spec `ad470e100c157f57` covers the four plan cache commands partially
and witnesses all 17 of their extracted options. The offline suite
passed 306 tests, and 738 documents and libmongoc reproduced the
inventory. Memory passed five histories with 78 steps. Durable Mako
and independent MongoDB 8.0.38 each passed six with 99 steps. The
collation predicate checks the mandatory locale and the documented
defaults of any optional fields. This checkpoint covers empty plan
inventories, filter management and explanation, leaving populated
entries and eviction for separate checks.

Spec `9f7c768c2476b9a5` adds a populated cache history. All 308
offline tests passed and 748 documents and libmongoc reproduced the
inventory. Independent 8.0.38 passed the 21 mandatory steps with
status 3 for `cache.version`. See the field definition and worked
example in the [interface](interface.md#plan-cache-and-index-filters).
Before implementation work, Mako memory failed `cache.initial`.
The first inventory after a find with two usable indexes was empty.

Mako commit `cb5369a57` implements the unsorted find trial from
`933010e97` for competing ordinary scalar single-field indexes.
The in-memory populated case passed 21 steps and the durable cache
suite passed 120. Both returned status 3 due to `cache.version`.
The focused Rust regression covered 260 documents, cursor batches,
changed bounds, projection, skip and limit. Formatting and Clippy
passed for the crate with the existing six vendored BSON warnings.
Mixed index families and general cost-based planning remain open.

### Persistent query settings

Spec `778a826d2f8aebe4` adds the two query settings commands and
`$querySettings`. The extractor recognizes the alternate field-type
heading and the ledger follows the nested settings object. The source
gate verified 754 documents and libmongoc, and 314 offline tests passed.
Independent MongoDB 8.0.38 passed 19 scheduled histories and 118
steps including replica recovery. Mako memory rejected `shape.create`
on a configured member before implementation work.

Mako change `d4c7f0b97` adds a per-member catalog, typed shape
matching, explain annotations and find index selection. The memory
run passed 17 histories and 101 steps. The durable run passed 19
histories and 118 steps, including the two restarts. Three focused
Rust tests, formatting and Clippy passed for the crate. The vendored
BSON crate still reports six lifetime warnings.
The full memory run passed 493 histories and 4,179 mandatory steps.
The full durable run passed 509 histories and 4,371 mandatory steps.
Both returned status 3 for the eleven existing source reviews.

### Backup locks and operation filters

Spec `f7dbff9b6122cea6` has 631 mandatory rules. The source gate
verified 731 documents and libmongoc, and all 296 offline tests passed.
The independent 8.0.38 run passed six histories and 35 of 36 steps.
The `locks_all` control passed. The second step failed `backup.all`
for a request with both `$all: true` and a namespace filter. The
[8.0 manual](https://www.mongodb.com/docs/v8.0/reference/command/currentOp/#behavior)
and its [pinned source](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/currentOp.txt#L83-L93)
explicitly give the flag precedence. Preserve this mandatory rule
pending additional authoritative evidence. Memory failed this rule
before implementation work. All other lock checks passed on memory.

Mako commit `c262eca2e` implements `backup.all` from `5911d8d3b`.
Keep the visibility checks in the registry and ignore output predicates
only when selecting all operations. Each Mako profile passed all seven
histories and 36 steps with status 3 for source review. A focused Rust
test covering active and idle clients passed, as did formatting and
Clippy for the MongoDB crate. The vendored BSON dependency still
emits six lifetime warnings.

### Operation interruption

At `3b39488dc7204599`, the private two-connection interruption
history passed all 12 steps independently on memory, durable Mako
and MongoDB 8.0.38. The source gate verified 732 documents and
libmongoc. All 301 offline tests passed. The checker compiles
histories before test discovery so a shared specification error
is reported once. The ledger now covers 78 commands partially
and 273 extracted option paths, with 637 mandatory rules.

### Profiling controls and outgoing connections

Spec `559be8dfd5545a15` has 828 rules, nine additional review
questions and 300 witnessed option paths. All 378 offline tests
passed and 892 source documents reproduced the inventory.
The `connPoolStats` shape checks passed over OP_MSG and the C driver
in memory and on the independent MongoDB 8.0.38 run. The earlier
diagnostic reviews remain open.

The independent profiling check passed six of twelve histories and
37 of 72 steps. Four separate record checks passed. The six failures
concern `profile.note` and `client.profiling`, with 29 later steps
skipped. [The wrapper's output definition](https://www.mongodb.com/docs/v8.0/reference/method/db.setProfilingLevel/)
requires a previous filter for a note. Retain that obligation. The
manual enumerates levels but does not specify the response to 3.
The original rejection probe `profile.level` failed. Keep it under
review with a required check that this request cannot change settings.
Before implementation the Mako memory check failed six note assertions.

After `b16ee9eba`, both Mako backends passed all 72 profiler steps
in twelve histories, with status 3 for the reviews. The Rust guard
checks the first change, the other database, clearing an existing
filter and clearing it again. Formatting and Clippy passed.
Both backends also passed all 252 diagnostic steps in 39 histories.
The independent diagnostic run passed 243 of 252 steps. The earlier
three mandatory explain failures and six skipped steps remain.

### Diagnostics

Spec `c199a223db2c155b` checks buildInfo, connectionStatus and
listCommands over OP_MSG and the C simple command call. All 137
offline checks passed. Each target passed six diagnostic histories
with 12 steps. There are 325 mandatory rules, 38 partial commands,
35 partial C entry points and 95 witnessed options.

Spec `666735409807098c` adds collStats and dbStats for live data and
indexes, including scale and free allocation. The source audit covers
libbson inside the same pinned C archive. All 140 offline checks passed.
Each target passed eight diagnostic histories with 31 steps. There are
333 mandatory rules, 40 partial commands and 98 witnessed options.

Spec `6d3c8c8ed7b75622` adds dataSize range measurements and dbHash
selection. All 142 offline checks passed. Each target passed ten
diagnostic histories with 54 steps. There are 340 mandatory rules,
42 partial commands and 104 witnessed options.

Spec `892e14dff11da69e` adds per-namespace top metrics for CRUD and
aggregation. All 143 offline checks passed. Each target passed 12
diagnostic histories with 75 steps. There are 342 mandatory rules and
43 partial commands.

**Open source review for `diagnostic.host_scope`.** The
[hostInfo page](https://www.mongodb.com/docs/v8.0/reference/command/hostInfo/)
directs callers to use admin. The inferred requirement to reject a
non-admin request failed the independent 8.0.38 source check at
`1560a61c30f9e5a3`. Neither the response schema nor the pinned driver
resolves that inference. Keep rejection visible separately. No Mako
change follows from this observation.

Spec `b7d888874ad40e47` checks hostInfo and getCmdLineOpts through
OP_MSG and the C driver. All 145 offline checks passed. Each target
passed the 81 mandatory steps in 17 diagnostic histories and returned
3 for `diagnostic.host_scope`. There are 345 mandatory rules and 45
partial commands.

Spec `f82cb865c97e7da8` adds explain and the collection simple command
API. The source gate verified 638 documents and libmongoc. All 164
offline checks passed. The memory, durable and independent 8.0.38 runs
each passed nine explain histories with 85 steps. The contract now has
372 mandatory rules, 49 partial commands, 36 partial C entry points
and 108 witnessed option paths.

### Pipeline explanations

At `df4e66dcd25fff61` all 257 offline checks passed. Re-extraction
verified 682 documents and libmongoc. Every extracted aggregate option
now has a request witness. Execution modes, output restrictions,
ordering, deployment profiles and other combinations still need review.

**Open mandatory review for `explain.output`.** Both the
[8.0 command restrictions](https://www.mongodb.com/docs/v8.0/reference/command/explain/#restrictions)
and the [method restrictions](https://www.mongodb.com/docs/v8.0/reference/method/db.collection.explain/#restrictions)
prohibit execution statistics when the pipeline includes `$out`. The
[pinned text](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/includes/extracts-4.2-changes.yaml#L236-L249)
explicitly distinguishes planning. The independent MongoDB 8.0.38
check passed 12 of 15 histories and 112 of 121 steps. The rejection
failed in executionStats, allPlansExecution and the command default.
Retain the documented restriction as the implementation requirement
and keep independent validation open. The error code is unspecified.
The initial memory and durable runs each failed the three rejection
obligations. Separate histories keep each mode independently observable.

Mako change `7c9a7d305` implements the written restriction from
`42e9b043b` after parsing the output target. It leaves ordinary writes,
`$merge` and planner-only explanations available. The memory and durable
runs each passed 15 histories and 121 steps with exit 3 for the open
review. Memory also passed the 224 output steps and 155 merge steps
with their existing source review. Four focused Rust tests, formatting
and Clippy passed. The vendored BSON lifetime warnings remain.

### Metadata validation

**Open source review for `metadata.sparse`.** The
[8.0 createIndexes manual](https://www.mongodb.com/docs/v8.0/reference/command/createIndexes/#stable-api)
excludes the sparse option in API V1. At `095d01dab96f83c2` independent
8.0.38 validation failed the inferred rejection. Retain the documented
error and catalog predicates as separate checks. Require a coherent
command and catalog transition regardless of the review. Text index
rejection and sparse hint behavior remain mandatory. No Mako change
follows from this disagreement.

Spec `463b503079415c9b` models validateDBMetadata over four namespaces,
the strict index rules and the C client's command and finding results.
All 168 offline checks and source verification of 640 documents passed.
Memory, durable Mako and independent 8.0.38 each ran five histories
with 48 passing mandatory steps and returned 3 for `metadata.sparse`.
There are 381 mandatory rules, 50 partial commands, 36 partial C calls
and 112 witnessed option paths.

### Runtime settings

Spec `95c56dcf37d2a8f8` checks parameter values, runtime transitions,
strict rejection, query eligibility and restart. The field ledger now
recognizes the dynamic getParameter name, leaving eight unresolved rows.
All 148 offline checks passed. Independent 8.0.38 validation passed six
histories with 47 steps. Initial Mako validation failed three histories
at `settings.read` and `settings.write` for logLevel and notablescan.
There are 354 mandatory rules and 47 partial commands.

After Mako change `9446bfece` the memory profile passed five settings
histories with 43 steps and durable Mako passed six with 47. Six focused
Rust tests, formatting and Clippy passed. The tested scan policy covers
ordinary find planning. The log level has a bounded, engine-local value.

Spec `4b7a66ad846cb82e` checks log discovery, structured recent events,
the retired selector and nested verbosity updates. All 150 offline
checks passed. Independent 8.0.38 validation passed nine histories with
69 steps. Both Mako profiles initially failed `log.components` at the
first read. There are 359 mandatory rules and 48 partial commands.

After Mako change `607e98954`, memory passed eight histories with
65 steps. Durable Mako passed nine with 69. Ten focused Rust tests,
formatting and Clippy passed. Debug records contain a static outcome,
connection ID, category and severity. Query contents and namespaces
are excluded. Startup component settings still need a separate rule.

Spec `4dc448fc6db59aff` adds the configured standalone profile, recovery
with explicit overrides and the 8.0 parameter selectors. Source verification
passed for 629 documents and the C driver. All 153 offline checks passed.
Independent 8.0.38 validation passed 12 settings histories with 104 steps.
Memory Mako passed nine histories and blocked one because it did not
accept the startup verbosity document. Startup failures retain a failed
verdict and identify blocked histories without saving startup logs.
There are 363 mandatory rules.

Mako change `33e460a7d` adds integer component documents at startup.
Eleven focused Rust tests, formatting and Clippy passed. Memory passed
ten settings histories with 85 steps.

The full run at `4dc448fc6db59aff` passed all mandatory steps on each
target. Memory ran 270 histories and 2,313 steps. Durable Mako ran
274 histories and 2,340 steps, including four recovery histories.
The separate 8.0.38 specification run executed 274 histories and
2,340 steps. Each returned status 3 for the two open source reviews
above. No whole-interface pass is claimed.

### Database and cluster catalogs

Contract `a574c8870` checks collection identity, options, scope, view
changes, removal and stage placement. On the embedded router it also
checks sharding, requested owners and optional balancing attributes.
The manual labels this stage unsupported and first documents it in
8.0.10. The selected fields apply only to this patch profile. We leave
the reason subfields, time-series buckets, multiple shards and the
format on other patches open.

Mako `739ac0f0c` joins the physical collection UUID to the routing
metadata in a single transaction. The focused split, drop and recreate
test, formatting and Clippy passed. At `57c4ea0970139f95`, 626 offline
tests passed. Memory and durable each passed 9 histories and 58 steps
including the C command sequence. Both returned status 3.
The independent 8.0.38 check passed 8 of 9 histories and 53 of 58
steps. Its integer check for the configured MiB size failed. The
field table specifies an integer. `cluster_catalog.balance` remains
mandatory and under source review in `3e4e621ee`.

### Synchronized session records

At `ac44ee8be7c1ef28`, contract `8674ce882` adds the private refresh
profile, a constrained wait for the original session UUID and owner,
stored records with BSON dates, and an immediate durable restart. It
checks the first-stage, transaction and Stable API restrictions and
a libmongoc cursor over an unused UUID. The configured interval is a
fixture setting. The tests do not constrain the exact refresh instant,
the last use clock value, expiry, or replication to other members.

All 630 offline tests passed. Extraction verified 1,095 documents and
libmongoc 2.6.1. Memory passed 7 histories and 23 steps. Durable Mako
passed 8 histories and 35 steps, including the interrupted process.
Independent 8.0.38 validation passed 8 histories and 35 steps. All
three focused runs returned status 0.

### Authenticated session visibility

Contract `5a5d661a9` binds each local owner to a UUID from a live
authenticated C cursor. Owner-filtered lists permit additional sessions
of those owners. Repeated IDs, credential changes, missing cursors and
foreign owners fail the check. Stored list selectors use an unused UUID
so access checks remain independent of refresh timing. A separate
operator can select either user, both users or all users. Neither cursor
may be invalidated by a denied listing.

All 632 offline tests passed. At `fd5b1938a9b0610b`, memory, durable Mako
and the independent 8.0.38 check each passed both histories and 58 steps
in this TLS case. Stored records for multiple authenticated users after
synchronization and a refresh concurrent with local enumeration remain
open.

### Query analyzer settings and sampled requests

Settings contract `ebeb606d7` and workload contract `66fb4e7da`
exercise a fresh replica and a single config shard. The timed profile
uses a replica. It requires an active sampler, a sampled find and
matched update, read and write metrics, namespace isolation and
the disappearance of a stored UUID after the retention interval.
Source verification covered 1,123 documents and libmongoc 2.6.1.
All 641 offline tests passed.

Mako `881ea2424` stores UUID-checked settings and sampled requests
in private key ranges. Three focused Rust checks, formatting and Clippy
passed. The first implementation covers ordinary find and update
requests outside transactions. It limits a sample to 512 KiB and the
pending queue to 8,192 entries or 16 MiB. A full queue, a failed command
or oversized input can leave the operation unsampled. Unflushed samples
can be lost on interruption. Other command types, multi-member rates
and longer workload measurements remain open.

At `823942df55bfff22` memory and durable each passed 15 configuration
histories and 72 steps. Both returned status 3. Independent 8.0.38
validation passed 14 histories and 71 steps. The documented ignored
rate in off mode was rejected. `sampler.ignored` remains mandatory
under review in `85218bec5`. The `ns` example passed its separate
check but the stage reference still names `namespace`. The timed
suite passed 3 histories and 33 steps on each target. Its waits
took about a minute and stay out of the fast suite.

The authenticated client cases in `f000fc0ae` separate permission
to configure an analyzer from permission to inspect samples. Two
histories and 27 calls passed on each target under TLS with a private
replica. These cases use synthetic records. Filter and update bodies
can contain application data.

### Large events and resume points

Contract `6477abe7a` and digest `592c0e3d42cde591` model one final
split stage, intact top-level fields, ordered indexes and distinct
opaque tokens. A projection forces two smaller fields into the first
piece and a single larger field into the second. Resume independently
from each boundary and verify the following small insert. The manual
three-fragment example checks the complete 16,776,223-byte image.
The libmongoc watch follows driver test 19 with 10 MiB values.
Rejections cover invalid stage placement, an indivisible 20 MiB
field and a large event without the stage.

Extraction verified 1,139 documents and libmongoc 2.6.1. All 668
offline tests passed. Each deployment passed the setup and nine
histories, 70 steps total. Execution took 2.292 s in memory, 14.851 s
on durable Mako and 4.085 s in the independent 8.0.38 check.
Combinations near the exact byte threshold, cross-member resumption
and interruption during fragmentation remain open.

### Query statistics access

The [access model](mongo80/query_stats.py) specifies admin placement,
required transformation options, an empty account, the monitor role and
a reader with one cluster action. The command page requires an extra
privilege to transform identifiers. Mako missed that check in the
limited reader case. Commit `922250bb9` enforces the rule from
`8cd15d7d1`. The focused Rust authorization test, formatting and Clippy
passed. The offline gate passed 679 tests.

Under contract `70208f5791d05370` memory passed 6 histories with
20 steps. Durable storage passed 6 histories with 20 steps. Independent
MongoDB 8.0 validation passed 6 histories with 20 steps.

The stage carries an unsupported warning. Successful collection of
statistics, result shape, retention, transformation and the case of
a user with only queryStatsReadTransformed stay open. The stage page
requires both actions while the privilege reference describes the
transformed action as sufficient for either form.

### Foreground and background maintenance

The [maintenance suite](mongo80/maintenance.py) uses a private process
per automatic configuration and a four-principal permission matrix.
The first Mako run exposed a replica that accepted `reIndex` and a
missing grant for `autoCompact`. Inspection found that the primary
ignored the `force` gate. Commit `22a5d011d` applies the written rules
before member-local dispatch, separates cluster and collection
permissions and rejects re-enabling a running worker. Five focused
Rust tests, formatting, Clippy and 691 offline tests passed.

Contract `ca032ec4c0314506` passed 11 histories with 129 steps in
memory. Durable storage passed 12 histories with 147 steps including
the restart. Both verdicts remain open for review. Independent
MongoDB 8.0.38 validation passed 11 of 12 histories and 145 of 147
steps. Only `maint.same` failed and one later step was skipped.
The manual says calls while active fail. Whether an identical
enable is covered during continuous operation needs clarification.
Keep the changed-settings, stop and restart checks independent.

### Index build quorum

Commit `0518eb48a` froze `142be629daf76ddb` after 695 offline tests.
The model covers changing a live quorum and rejects a request on
part of a group or a disabled build. Wire and driver cases address
completed or missing builds, checking the surviving catalog and
constraint. Mako memory passed 6 histories and 41 steps in 0.258 s.
Mako durable passed 6 and 41 in 0.181 s. Independent 8.0 validation
passed 6 and 41 in 1.924 s. A live change still needs a wire history.

### Three voting members and primary handoff

Commit `9b52459a4` froze the first voting profile under
`94eb2ad263658e52`. An initial durable launch failed before initiation.
The launcher now drains diagnostics through a private file and looks
for complete local notifications. Mako accepts the literal localhost
identity in the peer configuration and verifies the corresponding
local socket. The launcher can request the initial Raft leader's
listener to deliver the one initiation. No readiness marker supplies
an API verdict. Two Rust identity tests and the lint gate passed.
At `f7d528460` the offline gate passed 702 tests. Mako durable passed
3 histories and 20 steps in 2.224 s. Independent 8.0 validation
passed 3 and 20 in 27.249 s.

Commit `8bee66dd5` added a private election with one candidate
temporarily frozen and idle catch-up abort refusals. Contract
`a612ef36c23ab8c8` passed 705 offline tests. Mako durable passed 6
histories and 51 steps in 6.455 s, including the second setup.
Independent 8.0 validation passed 6 and 51 in 66.047 s.

Commit `44b58b6ad` added interruption and rejoin under
`43aff5a85704e6c1`. The focused case requires all-member journal
acknowledgment before interruption, majority progress, a write
concern timeout that preserves the insert and catch-up from the same
storage. Mako durable passed 2 histories and 22 steps in 2.816 s.
Independent 8.0 validation passed 2 and 22 in 29.753 s. The offline
gate passed 708 tests. Verification covered 1,155 documents and
libmongoc 2.6.1. The memory backend cannot run this profile.

### Live quorum change

Contract `c436a0e6c` required the complete two-index group to remain
pending while one voter was stopped. Mako completed early in both
histories. Commit `cbb87a141` records the shared quorum in the pending
catalog. The primary waits outside the write gate for peer application
through the scanned keys. It rechecks the current threshold before
publishing and checks uniqueness across intervening writes. Ten
focused Rust tests and the formatting and Clippy checks passed.

Commit `51d03b6d5` overlaps at most two such deployments within the
six-worker limit. The full run of `aed3ff8dec2088c5` used harness
`184c8ed688f90a7`. A later source verification found that the
duplicate-key citation ended five lines beyond the end of the insert
page. Treat this run as diagnostic only. Mako memory passed 1,376
histories and 9,515 steps in 300.303 s. Mako durable passed 1,418
histories and 9,960 steps in 300.228 s. Each returned status 3.
Independent 8.0 validation passed 1,320/1,418 histories and 9,702/9,960
steps in 404.793 s. All 98 failed assertions have open mandatory
reviews. No deployment was blocked.

Commit `9c144cd29` corrected the source range with no change to the
obligation and added offline bounds for all locked documents and
cited C source files. Source verification passed for 1,156 documents
and libmongoc 2.6.1. Contract `a6c3ee72558662f5` passed 713 offline
tests. The live quorum suite passed 4 histories and 43 steps on Mako
durable in 2.702 s and independently on 8.0 in 27.802 s. The
concurrent duplicate aborted the whole build while preserving both
documents. Tag-based thresholds, election during the build and
resumption of replicated pending builds remain open.

### GridFS

Commit `df5de2193` extracted seven upload vectors, including published
legacy checksums. Its recovery schedule interrupted after ordinary
writes. Independent validation could not establish the last bucket
survived that interruption. Discard those recovery results. A review
of every storage history found the two process-setting resets and
the explicitly inconclusive unflushed oplog experiment as the only
other schedules without an immediately preceding durability boundary.

Commit `2353fd207` requests journal acknowledgment for each GridFS
insert in the recovery case and validates every hand-written recovery
schedule. The expected bytes are unchanged. Contract `1b584e26ad0b7346`
passed 717 offline tests. Mako memory passed 2 histories and 72 steps
in 0.248 s. Mako durable passed 3 and 108 in 0.647 s. Independent 8.0
validation passed 3 and 108 in 2.241 s.

Commits `60782eccb` and `4004617e1` added C stream calls, abort,
deletion and four damaged-download cases. Contract `a2cd077c14eff25f`
passed 721 offline tests. Source verification covered 1,164 documents
and libmongoc 2.6.1. Mako memory passed 8 histories and 296 steps in
0.671 s. Mako durable passed 9 and 332 in 0.876 s. Independent 8.0
validation passed 9 and 332 in 2.639 s. Keep the explicit deprecated
file command separate from ordinary uploads. Multi-batch file cursors,
large streams, generated file IDs, revisions and sharded buckets
remain open.

### Version and outgoing connections

The [node rules](interface.md#version-and-outgoing-connections) in
`df7b56fa8` check confirmation of the current feature version and
local outgoing connection requests. Contract `a41ee5f6756277ad`,
harness `522d9184b921a79`, passed 725 offline tests with 1,169
source documents. Independent 8.0 validation passed 10 histories
and 64 steps in 9.579 s.

Both Mako profiles initially stopped at step 18 of
`driver-admin_permissions`. A principal with the cluster grant for
`dropConnections` could not use it. Commit `41773f3c2` checks
the named cluster action. Each Mako profile then passed 10 histories
and 64 steps. Memory took 1.438 s. Durable took 0.624 s.
No history changes the feature version or establishes that a live
outgoing connection was closed. Upgrade and downgrade remain open.

### File rotation

Source rules `d08d974d0` and `5342ea9d5` define a private file
destination, integer and server selectors, rejected requests, a UTC
archive, externally moved files and activity on a new connection.
The first Mako run rejected the startup options. Commit `76cc51c2a`
adds a file per listener. Rotation uses a private directory and
requires hard link support in rename mode. Existing archive names
are protected. The server bounds rotation comments to 1,024 characters.
Eight selected Rust tests, formatting and Clippy passed. Full diagnostic
output, audit files, signals and complete error behavior remain open.

Discard the first file observations after implementation. The harness
sampled before listener initialization on some startups. Commit
`d11a23473` requires a completed application ping before sampling,
regardless of target. Contract `d6aa2bc6cebc7e91`, harness
`7e9287ec6a1b4c6`, passed 732 offline tests. Both Mako modes
passed 5 histories and 11 steps, in 0.712 s for memory and 0.195 s
for durable. Both verdicts remain under source review.

Independent 8.0 validation passed 3 of 5 histories and 7 of 11 steps
in 4.417 s. Both server rotations with a comment failed the mandatory
message predicate. Their subsequent connection checks were skipped.
Both separate plain rotations and the C driver case passed. Retain
`log.comment` and resolve its scope against the documented timing
and destination before any release claim.

### Live certificate replacement

Commit `5310fcf6f` checks the [private TLS schedules](interface.md#live-tls-certificate-replacement).
Contract `a71f0c99e5a5b7eb`, harness `039fd9313955d3b`,
passed 739 offline tests with 1,172 documents and the pinned C driver.
Independent 8.0 validation passed 5 histories and 35 steps in 5.510 s.
Mako memory passed 5 and 35 in 1.656 s. Durable passed 5 and 35
in 1.383 s. No server change was required.

Replacement, missing and empty bundles, repair, connection continuity
and a custom message use a private loopback deployment without user
accounts. Authorization is tested on a separate authenticated TLS
standalone through the C driver. These results do not cover concurrent
reloads, full logging, revocation or an authority change.

### Clean shutdown

Commit `91a9c0c66` adds a separate [process exit observation](interface.md#clean-shutdown).
Contract `dedae93d0f0c8afa`, harness `66d3c64127042e9`,
passed 745 offline tests. Reproduction checked 1,175 documents and
libmongoc 2.6.1. Independent 8.0 validation passed 5 histories and
14 steps in 5.756 s. Durable Mako passed 5 and 14 in 0.716 s.
Memory passed 4 and 11 in 0.690 s with persistent restart excluded.
No server change was required.

The persistent check verified clean exit before restarting on the
same directory without a signal. A row acknowledged without an explicit
journal request was visible after restart. These checks establish
neither the wire reply shape on every termination nor the time allowed
to drain active requests.

### Audit prerequisites

Commit `c288b740e` checks three [audit rejection paths](interface.md#audit-prerequisites)
using contract `e4e39de89aa3f364`, harness `72680a6311ecff1`.
All 748 offline tests passed with 1,175 documents and the pinned
C driver. Each applicable run passed 3 histories and 11 steps.
Independent 8.0 validation took 2.939 s. Memory took 0.614 s and
durable took 0.418 s. No server change was required. These profiles
establish the rejection and subsequent availability of the server.
No enabled-auditing or authorized event delivery claim follows.

### Time series creation and measurement identity

Commit `a55f0ca07` implements the [measurement contract](interface.md#time-series-collections)
and an extractor for three driver examples. Contract `f704ffc9ea627b52`,
harness `fa31d6788bf79ca`, passed 755 offline tests. Reproduction
checked 1,203 documents plus the pinned driver. Independent 8.0
validation passed 24 histories and 74 steps in 3.126 s. Memory passed
23 and 67 in 0.394 s, excluding process recovery. Durable passed 24
and 74 in 0.449 s. No server change was required.

The historical driver input preserves two dates one millisecond apart
with the same identifier. Only that example disables TTL processing.
The separate durable check used ordinary settings, journaled both
measurements, verified the catalog and added a third measurement.
These examples do not establish automatic expiration behavior.

### Time series changes

Commit `a3a82aa02`, contract `55d586dec5fde82b` and harness
`148e1ab654ab188` extend the time series suite. All 759 offline
tests passed. Independent 8.0 validation passed 35 histories and 141
steps in 3.401 s. Memory passed 34 and 134 in 0.813 s, excluding
the durable restart. Durable passed 35 and 141 in 0.851 s.
No server change was required.

The checks include increases and decreases in span, an invalid mixed
change, expiry settings, metadata-only multi updates, prohibited writes,
matched and modified counts, and selective deletes with repeated public
identifiers. A driver history checks all survivors after each mutation.
The expiry settings alone do not establish timed deletion.

### Observed TTL removal

Commit `5dfefb174`, contract `4142f566abf2965d` and harness
`9803d729a645875` check the [background cycle](interface.md#background-ttl-removal).
All 763 offline tests passed with 1,204 documents and libmongoc 2.6.1.
The single 19-step history passed in 60.624 s on memory, in
60.548 s on durable storage and in 61.164 s in the independent
8.0 validation. All retained controls survived. No server change
was required. These timings describe the observed runs only. They
establish no removal latency guarantee.

### Routed measurement cursors

Contract `dc4bb3c32f9dcd3d` at `9139cd5c2` required every measurement
cursor to repeat the public collection name. The memory schedule
passed 9/9 histories and 51/51 steps. Independent 8.0 validation
passed 6/9 histories and 48/51 steps. Three find assertions required
source review, including a C command call.

The [catalog example and cursor specification](interface.md#measurement-cursor-names)
support the public and bucket names and require continuation using
the returned name. Commit `54b72ff30` limits both standalone and
routed reads to that pair. It adds a live cursor history and negative
checks for substitution, cross-database movement and omissions.
With contract `38ca69e1ceca639d`, harness `e194cb8fe7ae5ba` and
768 offline checks, memory passed 10/10 router histories and
55/55 steps, plus 35/35 standalone histories and 138/138 steps.
The independent 8.0 check passed 10/10 router histories and
55/55 steps, plus 36/36 standalone histories and 145/145 steps
including recovery. No server change followed the review. The
subsequent checkpoint adds typed C cursor calls on each deployment.

### Clustered index metadata and recovery

The [clustered model](interface.md#clustered-collections) at
`ce0787de6` includes three C driver cases and the published order
query. It also exercises seven rejected declarations, collisions,
catalog changes and interruption after journaled insertion. Contract
`8092394082632162` flagged the initial secondary build count on
memory. Independent 8.0.38 validation passed 12/14 histories and
54/66 steps with two initial count failures.

Commit `192d78a75` retains the original prediction under
`clustered.count`. The count definition, the catalog representation
and the statistics definition support including the clustered
identifier. The distinction between index size and logical count
is important here. A separate schedule checks adding and dropping
a secondary index, with catalog and statistics checks independent
of the disputed build counters. All 774 offline checks passed.
Re-extraction covered 1,216 documents plus libmongoc 2.6.1.

Contract `7e5be7b477ced887` and harness `2fc9d7964e782b9` passed
13/16 histories and 72/97 steps on independent 8.0.38 validation.
The three failures reached the same count rule and skipped 22 steps.
The rule remains open pending a documented decision on build
accounting. Commit `5d50fc112` applies the logical definition to
Mako's immediate and published build replies. The focused Rust test,
formatting and Clippy passed. Memory passed 15/15 histories and
77/77 steps. Durable passed 16/16 histories and 97/97 steps. Both
returned status 3 for the open review. The separate memory router
run passed 11/11 histories and 58/58 steps.

### Clustered date expiration

At `15fcba0d5`, contract `83bbb5a4ec8419f7` and harness
`1dc4c2be34d5287` extended the [TTL cycle](interface.md#background-ttl-removal)
to two clustered collections. The old identifier must disappear only
from the one with an expiration setting. All 775 offline tests passed.
Each target completed 29/29 steps. Memory took 60.540 s, durable
storage 60.544 s and independent 8.0.38 validation 61.144 s. Neither
the observed durations nor the polling budget set a removal deadline.

### Projected wildcard indexes

Commit `a0fe02c18`, contract `182c97c37592a01f`, harness
`548b1f8f52a49f2`, adds the [projection model](interface.md#wildcard-index-projections).
All 779 offline tests passed. Source extraction verified 1,227
documents and libmongoc 2.6.1. Memory passed 23/23 histories
and 91/91 steps in 0.244 s. Durable passed 24/24 and 104/104 in
0.363 s. Independent 8.0.38 validation passed 24/24 and 104/104
in 2.367 s. No server change was needed. The compound cases
target new builds from 8.0.18 onward. Upgrades, access plans,
coverage analysis and arbitrary multikey paths remain open.

### Engine declaration handling

The C extractor at `7251fc624` checks both unit test inputs and the
WiredTiger prerequisite. At `6cda66fbd` offline validation began
reusing checked inputs within each invocation. Two runs of the
780-test phase took 8.005 s and 7.957 s. Validation of actual source
lines remains independent. The ordered citations for all 320 operator
pages were preserved.

Contract `051577c8a810f1be` and harness `80a9a408365a105` at
`94f397aef` include 783 offline checks and 1,229 source documents
plus libmongoc. Independent 8.0.38 validation passed 10/10 histories
and 39/39 steps in 2.170 s. The Mako memory run failed six histories
at the collection or index parser. Commit `19cd137cd` moves engine
declarations to a shared validator, retains ordinary metadata,
checks strict mode and reloads the declared configuration.

Memory passed 9/9 histories and 31/31 steps in 0.151 s. Durable
passed 10/10 histories and 39/39 steps in 0.161 s. The memory time
series regression passed 36/36 and 141/141. Two Rust regression
tests, formatting and Clippy passed. Ordinary declarations cover
empty settings and the specified zlib example. Native compression
and general setting validation remain open. See the
[engine boundaries](interface.md#engine-configuration-declarations).

### Namespace moves and C handles

The [rename model](interface.md#namespace-moves) at `87a18d612`
had an isolation error. A source surviving the first local boundary
case occupied the next case's intended destination. Discard the
initial verdicts for that history. Commit `b50781b6d` assigns disjoint
names and checks destination absence before as well as after
the attempted moves.

At contract `5220f5ed0e9ea337` and harness `33977248d261e98`, all
788 offline tests passed with 1,234 documents plus libmongoc 2.6.1.
Memory passed 11/11 histories and 88/88 steps in 0.413 s. Durable
passed 12/12 and 109/109 in 0.322 s. Independent 8.0.38 validation
passed 12/12 and 109/109 in 4.296 s. This includes cross-database
reads on the renamed C handle, UUID preservation within a database,
replacement and cursor invalidation. No server change was needed.

### Validation modes and replica repair

The [inspection suite](interface.md#inspecting-a-clean-collection)
at `08abd8038` found a replica member accepting a standalone-only
repair request in Mako. Independent 8.0.38 validation failed the
standalone background prediction. The manual describes background
scans without identifying an exclusion for this deployment.

At `e1474c4f2` the original obligation remains under mandatory review.
A separate member scan checks the available replica profile. Contract
`40afdd1f36c9ffee` and harness `540ab3c88171865` passed 791 offline
tests and the 1,234-document source audit with libmongoc 2.6.1.
Independent 8.0.38 validation passed 14/15 histories and 88/91 steps
in 3.154 s, with one failure on `inspect.background` and two skips.

Commit `bfb999dfd` prohibits replica repair. The background scan uses
a committed read snapshot without a write to refresh index metadata.
All seven focused Rust tests, formatting and Clippy passed. Memory
passed 15/15 histories and 91/91 steps in 0.423 s. Durable passed
15/15 and 91/91 in 0.326 s. Both retain status 3. Inspection of a
clean collection does not establish repair of damaged storage.

### Routed batches and migration options

Contract `a5454f5cf91b0eca` at `345d884e7` covers the three states
of partial read permission, including C find and getMore events,
and rejected chunk and range moves with migration flags. The
single-shard histories check subsequent merges, splits, ownership
and contents. Shard loss and transfers to another shard are open.

Mako `9fb15a00a` checks the migration concern requirement and
accepts the default with throttling. The parser unit test, formatting,
Clippy and 795 offline checks passed. Memory and durable profiles
each passed 9 histories and 98 steps with a source review verdict.
Independent MongoDB 8.0.38 validation passed 8 histories and 92
steps. The failure at `migration.throttle` skipped five subsequent
steps. The documentation leaves the ordering of same-owner no-op
recognition and option validation unclear. Keep the rule under
mandatory review.

### Search index selectors and array paths

The manual describes the fields of individual search index models
under dotted table labels. `71e86f7e6` keeps the labels and binds them
to array element paths. The ID form for updates and drops and both
invalid selector combinations supplement the 13 extracted driver
cases. The checks enforce omission on the wire. All 797 offline
tests passed. Memory, durable and independent 8.0.38 runs each passed
31 histories and 109 steps including setup. The self-managed replica
profile provides only rejection evidence for the hosted commands.

### Encrypted metadata boundaries

Contract `f2443adab53691ba` at `c5905aff4` checks two incomplete
declarations and unauthorized compaction and bulk writes. After
separating driver and raw catalogs, each target passed 5 histories
and 41 steps. The initial shared catalog broke a fresh-name precondition.
`de7875970` adds a scheduler check for reused private catalogs.
All 804 offline tests passed including the overlap counterexample.

The field ledger now witnesses 437 option paths and 92 argument rows.
Only 497 of those rows have type checks. Forty-five command pages
lack a field table in this inventory. Declarations and options can have
rejection-only examples. These counts cannot imply encrypted operation
support, full command coverage or release readiness.

### Deprecated logout

The first repeated logout assumption treated an unchanged anonymous
identity as an acknowledgment. `2e28c1537` now separates the local
first-user exception from the post-login access check. Preserve
`client.logout_denied` for review pending a command-specific source.
Contract `e0c2acf27c4eb07b` passed all 806 offline checks. Each
of memory, durable and independent 8.0.38 passed 2 histories and 21
steps. Their verdicts remain under source review. The histories
verify identity loss, subsequent denial of a formerly readable
collection, repetition and a new login on a fresh C client.

### Certificate login

Contract `2a1527d7531dbcb2` in `7b652d3fe` registers an external
test subject using the C client. A temporary authority issues
distinct server and client certificates. Verify the client purpose,
subject, protected key files, optional username, password omission,
missing-certificate rejection, authenticated role, read privileges
and loss of access after logout. Generic C commands check the first
application call after a new client login. No holder of a certificate
receives write access. The account setup uses a separate client.

All 809 offline tests passed and each independent target passed six
histories and 35 steps. Certificate revocation, rollover during a
login, complex names and cluster member identities remain open.

### Internal diagnostics

Contract `2903ee4b9cae0b9f` in `8e4156ae3` checks diagnostics on
admin, including an available grant during a backup lock and the
documented server scope. The current-client probe requires content
beyond common metadata. The response field name and address semantics
are unspecified. Keep these commands internal.

Mako `3201b48ca` adds the inactive conversion mode to backup lock
requests and removes the member-only command from router admission
and listing. Both Rust tests, formatting, Clippy and 813 offline
tests passed. Memory and durable each passed 5 histories and 19 steps.
Independent 8.0.38 validation passed 3 histories and 14 steps. The
failed `locks.report` and `locks.router` obligations remain under review
and three dependent checks were skipped.

### Included field tables and address restrictions

`3be7b6e01` follows ten reviewed include sites, preserving their
source positions. They add 24 request option rows, 31 result rows
and five shell parameters. This resolves an omission in the previous
437-path inventory. The revised ledger covers only recognized tables.
It still requires syntax and prose reviews.

`77e042acf` checks replacement of role and user address restrictions
and an admitted TLS connection with explicit and inherited restrictions.
The IPv4 predicate tests nonmatching pairs offline. All 819 offline
checks passed. Contract `66925f221ff48c84` passed 3 histories and
22 steps independently on memory, durable and MongoDB 8.0.38.
Live rejection of incompatible grants and IPv6 are outside this case.

### Hosted definition fields

`b100830ac` covers the create and update forms of the standard
search definition fields. The manual supplies static and dynamic
mappings, French and simple analyzers, a stored-source exclusion
and a synonym definition shape. Custom analyzers are limited to
an explicit empty list. After 820 offline checks, each target passed
41 histories and 144 steps including setup. The local rule continues
to require rejection. No hosted service was contacted.
The ledger at `af3ac703300282f8` witnesses 461 option paths and
92 argument rows. 521 rows have type checks.

### Unsharded movement and post-move recovery

Contract `a36c54054f4871a8` from `d59d52494` defines online edits,
cancellation, the five-minute minimum for completion and collection
placement. The initial Mako run replied too soon in both histories.
Implementation `81f0159ac` uses the approved peer, a private staging
collection, byte verification and a flush before catalog publication.
The donor is rechecked inside the publication transaction.
Commit `42cfa1168` adds fast tests for cancellation, publication,
rollback and copy integrity. Fourteen focused tests passed. A live
working-tree run was discarded when the specification changed. Only
the frozen rerun counts here.

| Independent run | Histories | Steps | Seconds |
| --- | --- | --- | --- |
| Mako memory | 4 / 4 | 106 / 106 | 300.367 |
| Mako durable | 4 / 4 | 106 / 106 | 300.354 |
| MongoDB 8.0.38 | 4 / 4 | 106 / 106 | 334.480 |

Contract `5fc8caa1725a789a` at `96f5fe9c3` adds a C simple
command move and a separate recovery history. The recovery case
interrupts both members after explicit flushes, reopens their stores
and verifies ownership and new writes. All 932 offline tests passed.

| Independent run | Histories | Steps | Seconds |
| --- | --- | --- | --- |
| Mako memory, C history and bootstrap | 2 / 2 | 28 / 28 | 300.381 |
| Mako durable | 4 / 4 | 103 / 103 | 300.538 |
| MongoDB 8.0.38 | 4 / 4 | 103 / 103 | 338.732 |

Both suites passed without pending source questions. Recovery does
not apply to the memory backend. Current Mako scope is an ordinary
untracked collection moving from the config shard to the paired
member, default identifier index, up to 256 documents and 4 MiB.
No reverse transfer, custom-index preservation, in-flight recovery
or guarantee on write blocking duration is claimed. A failure after
a remote rename may leave an unpublished copy on the recipient.
The original donor remains authoritative until the catalog commits.

### Populated range transfer

Contract `bc2de5a7c0eb649e` from `908b06a2e` defines two interval
selectors, blocking deletion, independent member inspection and
UUID-bound placement checks. Mako initially rejected a registered
recipient. A later run caught a missing collection generation on the
merged cursor, also reproduced by the memory unit tests. Commit
`9e7ed3633` implements the bounded handoff and keeps that generation.
All 937 offline checks and 18 focused Rust tests passed.

| Independent run | Histories | Steps | Seconds |
| --- | --- | --- | --- |
| Mako memory | 4 / 4 | 140 / 140 | 0.572 |
| Mako durable | 4 / 4 | 140 / 140 | 0.498 |
| MongoDB 8.0.38 | 4 / 4 | 140 / 140 | 4.032 |

The [partitions suite](mongo80/partitions.py) passed without source
questions. It covers single-owner writes, a global projected sort
with skip and limit and a three-batch cursor. Mako requires a stopped
balancer, one transfer to an absent recipient namespace, a default
index, integer identifiers and bounded reads of up to 256 rows and
4 MiB per member. Mixed-owner batches, streaming large scans, other
shard keys, active migrations on restart, automatic redistribution,
distributed snapshots and further transfers are open.

### Controlled loss of the range owner

Specification `d4aa43f593a588e0` from `e1fee370e` adds loss of
only the data shard. The original memory run rejected an authorized
partial read. Mako change `87a8cceb0` restricts this exception to
broadcasts with explicit permission and an unreachable registered
member. Nineteen focused Rust tests passed, including rejection of
invalid peer replies. All 941 offline checks passed. The source
inventory reproduced 1,266 documents and the pinned C driver.

| Independent run | Histories | Steps | Seconds |
| --- | --- | --- | --- |
| Mako memory, loss only | 2 / 2 | 46 / 46 | 0.359 |
| Mako durable | 4 / 4 | 100 / 100 | 0.396 |
| MongoDB 8.0.38 | 4 / 4 | 100 / 100 | 50.741 |

All three passed the [applicable schedules](mongo80/outage.py)
without source questions. The interruption covers the full duration
of an initial broadcast and targets a single-member replica set.
Partial recovery from loss during a cursor read remains open.
Recovery after an explicit flush covers committed placement and
the available owner's new write. No active handoff is interrupted.

### Mixed-owner write batches

The [mixed histories](mongo80/partition_batches.py) in `7757b9ba3`
exercise ordered prefixes, continuation in unordered mode, original
error positions, two upserts, matched no-ops and deletes across owners.
Two C histories check a single monitored insert_many and cursor reads.
The initial Mako run rejected mixed inserts and failed both client
count checks. Implementation `b9d928d60` groups ordered runs and
maps errors and upserts back to the original batch positions.
All 945 offline checks and 21 focused Rust tests passed.

| Independent run of contract `3dd4ebd72148c51b` | Histories | Steps | Seconds |
| --- | --- | --- | --- |
| Mako memory | 10 / 10 | 201 / 201 | 0.478 |
| Mako durable | 10 / 10 | 201 / 201 | 0.392 |
| MongoDB 8.0.38 | 10 / 10 | 201 / 201 | 4.268 |

These profiles passed without source questions. The supported Mako
path requires acknowledged, nontransactional requests of at most
256 statements with explicit integer identifiers. Retryable batches,
concurrent handoff, failures during dispatch and the cross-namespace
bulkWrite command across owners remain open.

### Finite range selection during initial ingestion

Contract `2a77331ea1915b4b` from `f49d943a9` has the eight small
[moveRange examples](mongo80/interval_moves.py) and one C history.
The first Mako run rejected the remote destination. Implementation
`c34ecb19d` infers an omitted endpoint, adds only needed interior
cuts and transfers that interval in the same publication transaction.
The rollback test checks the original three chunks and all donor rows.
All 949 offline checks and 23 focused Rust tests passed.

| Independent run | Histories | Steps | Seconds |
| --- | --- | --- | --- |
| Mako memory | 18 / 18 | 328 / 328 | 0.805 |
| Mako durable | 18 / 18 | 328 / 328 | 0.630 |
| MongoDB 8.0.38 | 18 / 18 | 328 / 328 | 8.457 |

No source questions were active in these cases. The same Mako
size and topology limits as the populated transfer apply. The
contract requires a single finite source range below the default
size threshold. A large or jumbo range, multiple source chunks,
custom range sizes and donor cleanup timing are open.

### Routed reads after growth

Frozen rules at `b0263dcd4` (`3d43db5b8ac69126`). Before implementation,
all five growth histories failed on memory after successful writes.
A distributed read still used migration copy limits. In `07fa830de`
the two sources feed bounded batches to the existing sorter. Point
reads target the identifier and a peer cursor is checked before each
continuation. The migration limits themselves remain.

All 972 offline checks and 24 focused Rust tests passed. Clippy
passed with the existing dependency warnings. Independent
`partition-growth` runs passed ten histories and 276 steps each
on memory, durable storage and MongoDB 8.0.38. Five histories are
setup. A cursor test drains 566 projected rows. Byte cases retain
a full payload on targeted reads. The router still sorts before
returning the first batch. Concurrent growth, cursor interruption
and spills under pressure remain separate work.

### Targeted atomic writes

Rules `bd68b39fc205530d` in `0ad12a7dc` precede routing
implementation `ab6a211f3`. All 974 offline checks passed.
Each `partition-atomic` run passed four histories and 125 steps on
memory, durable storage and MongoDB 8.0.38 independently. A wire
history inspects both members after each operation. A C history
checks command monitoring and return images. There are two isolated
bootstraps. Clippy and 25 Rust checks passed. The earlier
`3d43db5b8ac69126` shard-loss suite passed 100 steps on durable
storage after the scan change. Its fast memory run passed 1,690
histories and 13,246 steps, with source review still open.

### Results from both owners

Contract `884ebe5e844c44b1` in `28dd593f1` adds separate owner
counts with a global window, distinct keys and seven read stages.
All 978 offline checks passed. MongoDB 8.0.38 passed six histories
and 192 steps of `partition-results`. Mako commit `bf0d389df`
passed four histories and 98 steps in memory and six histories
and 192 steps on durable storage, including reopening both stores.
Clippy and 26 Rust checks passed. Each run included separate
placement setups. The pipeline takes a disk snapshot of input rows.
Plan controls, joins, write stages and concurrent changes during
collection of that snapshot remain outside this profile.

### C cursor ownership and reply conversion

Contract `44231f0711b869e9` in `08083fb6e` reached 243 public C
declarations with witnesses. All 982 offline checks passed. The
`cursors` suite passed 12 histories and 552 steps separately on
Mako memory, Mako durable and MongoDB 8.0.38. The server-free C
suite passed 636 calls in ten histories, including 46 calls on
supplied command replies. The two obsolete hint entry points lack
exported symbols in this build. Open-reply continuation, exhaust
clones and concurrent use remain outside the ownership profile.
The preceding fast memory check of `884ebe5e844c44b1` passed
1,698 histories and 13,469 steps with source review still open.

### Individual C client bulk calls

`1edea951d` freezes contract `128acfd20e92eb3f`. All 987 offline
checks passed. The 1,662 deployment histories now require 1,833
rules and 14,166 steps. Calls cover 310 of the 769 reachable C
declarations. All 68 functions declared in `mongoc-bulkwrite.h`
have named examples. The six new programs model immediate append
errors, detached and empty calls, a mixed session write and three
duplicate-key outcomes. Local execution passed 676 calls across
12 histories with no connection. The `bulk-handles` suite passed
seven histories including setup and 252 steps on each independent
target, Mako memory, Mako durable and MongoDB 8.0.38. The contract
still excludes splitting the submitted command, unacknowledged
execution and concern failures for these handle lifetimes.

### Single-collection C bulks

At `1eadfe9717494675` in `0209661d3`, all 992 offline checks passed.
Every entry point in the collection bulk header and its collection
constructor now has a named example. Total C coverage reached 342
functions. There are 1,669 deployment histories, 14,320 steps and
1,841 required rules. The new programs check options, binding
failures, command grouping, offsets and an explicit session. The
[server-free programs](README.md#driver-tests-without-a-database)
passed 714 calls in 16 histories. The combined `bulk-api` suite
passed 14 histories including setup and 406 steps independently
on memory, durable storage and MongoDB 8.0.38.

A profile audit found that the three prior single-client duplicate
setups and two new grouping setups used a replica-only implicit
session assertion on a standalone connection. Generate them with
the ordinary standalone insert model. The offline gate now rejects
this rule outside the replica profile. All 18 applicable implicit
session calls remain in that profile. Use the revised programs above
for the client bulk cases.

### Upstream collection bulk histories

The 16 programs in `e14568e0e` use contract `f293186003eba943`.
All 1,002 offline checks passed. Source verification covered
1,270 documents and the pinned C driver. The audit reached 170
published 8.0 candidates. The `published-bulk` suite passed 16
histories and 327 steps separately on Mako memory, Mako durable
and MongoDB 8.0.38. The unsorted single-update example requires
a consistent modification count and readback in the same run.
These checks cover the indicated primary index hints, comment,
variables, two sorted single writes and filtered array changes.
The other eight examples in the selected files have version
guards excluding 8.0.

### Estimated counts and database aggregates

The pinned programs add ten source audits. The model supplies
the estimate for an existing collection, an absent namespace and
a view, a local refusal of an explicit session and a projection of
one opaque cached session. The count peer checks an error reply
and a dropped connection with retries disabled.

Contract `8f849686ef679db9` left the local observation exposed to
the first cache refresh. A durable run failed at step 5 of
`driver-local_source_1` with no projected row. A clean rerun passed
31 steps. This does not establish which refresh ran. The manual
defines a periodic transition to the shared store. Contract
`60240393230ba177` uses a separate probe UUID and observes that
transition before each measured history in an isolated deployment.
The projection must still return exactly one row. No retry is
permitted for the projection. This change required no Mako edit.

- Both compiler seeds yielded 1,726 identical history digests.
  The three changed entries were the store setup and the two
  database aggregation histories. All 1,008 offline tests passed.
  Extraction verified 1,271 documents and libmongoc 2.6.1.
- The memory profile passed 12 histories and 47 steps.
- The durable profile passed 12 histories and 47 steps.
- The MongoDB 8.0.38 profile passed 12 histories and 47 steps.
- Each count peer received its one permitted request. Both passed.

The estimate rules concern quiescent data. Orphans, abnormal
shutdown estimates and additional deployment profiles remain open.

### Literal stored keys

Contract `4f9939578f6a9372` adds 44 source programs and a
path-versus-key projection. The eleven suites also have fifteen
other-version tests. No older history digest changed. Both
compilations produced 1,771 digests. Re-extraction verified
1,271 documents and libmongoc 2.6.1. The offline suite passed
1,013 tests. The compiled inventory has 1,739 deployment
histories, 15,022 steps and 1,851 rules.

- The memory profile passed 45 histories and 344 steps.
- The durable profile passed 45 histories and 344 steps.
- MongoDB 8.0.38 passed 45 histories and 344 steps.

Each report has a source-review verdict. The restriction on
dotted subfields in identifiers conflicts with the C example.
Keep `client.id_dotted` open irrespective of the execution
results. These cases cover the documented bounded names,
one embedded identifier at a time and complete readbacks.

### Published update pipelines and local validation

Contract `af3825709e46fb92` adds five successful pipeline programs
and nine validation failures. Re-extraction verified 1,271 documents
and libmongoc 2.6.1. The offline suite passed 1,017 tests. The
two compiler seeds yielded the same 1,785 digests. Four earlier
wire histories also cite the clarified pipeline identity rule.

- The memory profile passed all 14 histories and 120 steps.
- Durable passed all 14 histories and 120 steps.
- MongoDB 8.0.38 passed all 14 histories and 120 steps.

The negative cases check the direct, collection bulk and client
bulk APIs separately. Successful array encoding and the preservation
of existing identity after promotion do not establish upsert
semantics or support for arbitrary changes of identity.

### Partial results and client bulk exceptions

Contract `4bef665e86401c84` adds seven published deployment
programs, two independent wire cases and three scripted driver
conversations. The compiler produced 1,797 identical digests on
two seeds. Re-extraction verified 1,271 documents and libmongoc
2.6.1. The offline suite passed 1,023 tests.

- The memory profile passed all nine histories and 27 steps.
- The durable profile passed all nine histories and 27 steps.
- MongoDB 8.0.38 passed all nine histories and 27 steps.
- The C peer passed three histories. It received one bulkWrite per
  connection with two separate document sequences. The generated
  identifier matched the corresponding monitored event. Command
  rejection and acknowledged insertion with a concern error had
  separate result and exception requirements.

Only the published unbound variable and independent point deletes
are added to the unordered model. The peer scripts exercise reply
processing without claiming deployment failpoint behavior.

### Raw write and database cursor replies

Contract `7ef662350b1ba7b1` adds four synthetic command rejection
histories and separate wire and cursor histories for one failed
inline merge. Two seeds produced 1,803 identical history digests.
The offline suite passed 1,027 tests. Re-extraction verified 1,271
documents and libmongoc 2.6.1.

- Memory passed both merge histories and all six steps.
- Durable passed both merge histories and all six steps.
- MongoDB 8.0.38 passed both merge histories and all six steps.
- The C peer passed all four write error cases. Each single write
  retained the raw command document in a one-element errorReplies
  array. All three client bulk scripts passed after generalizing
  the document sequence checker.

The test checks one failed merge input. No assertion about
earlier writes in a larger merge follows from this check.

### Unacknowledged index hints

Contract `4eaacbd3321fdadd` covers the 26 applicable cases among
52 examples in thirteen unified programs. All 1,031 offline checks
passed. The two compiler seeds produced 1,855 identical digests.
There were 26 additions to each of the deployment and peer ledgers.
Re-extraction verified 1,271 documents and libmongoc 2.6.1.

- Memory passed 26 histories and 108 steps.
- Durable passed 26 histories and 108 steps.
- MongoDB 8.0.38 passed 26 histories and 108 steps.
- The C peer passed 26 unacknowledged scripts. Each received one
  request with moreToCome and sent zero application replies. All
  four acknowledged raw error scripts also passed.

The follow-up read targets an excluded identifier. Completion of a
write with w zero makes no durability or successful mutation claim.

### Inherited preferences on output pipelines

Contract `895d8c4294e640f3` adds four C histories. Both compiler
seeds produced 1,859 identical digests. All 1,034 offline tests
passed. Re-extraction verified 1,271 documents and libmongoc
2.6.1. There are 1,794 deployment histories and 15,301 steps.

- Memory passed seven histories and 38 steps with the required setups.
- Durable passed seven histories and 38 steps with the required setups.
- MongoDB 8.0.38 passed seven histories and 38 steps with those setups.

These primary fallback tests do not demonstrate secondary execution.
The pinned CRUD group has 364 cases in 123 files. All 238 applicable
cases have selected assertions checked from source. The remaining
126 target other versions. At this snapshot 109 of the 238 case
audits still lack a named executable history.

### Published CRUD programs checkpoint

Tree `ab037586aef9`, contract `3229a5e2c316622d`, passed the pinned
source audit and 1,039 offline tests. The 109 additions bring the
CRUD directory to 238 linked ordinary candidates. The other 126
have version guards outside 8.0. Of the linked cases, nine require
a synthetic peer. An audit checks the selected assertions in the
[case index](README.md#published-driver-cases).

The focused `crud-programs` run includes one replica bootstrap. The
MongoDB 8.0.38 check passed 110 histories and 345 steps in 4.617 s.
The independent memory check passed 110 histories and 345 steps
in 1.990 s. The durable check passed 110 histories and 345 steps
in 2.193 s. The cases include multi-database writes, inherited
concerns, failure postconditions and successful reply events on
sorted writes. They leave routing, arbitrary failures, concurrency
and other C driver families open.

### Versioned driver programs

Tree `7aadc14fffbe`, contract `121b28a21a19b571`, passed the source
audit and 1,045 offline tests. The [versioned programs](interface.md#stable-api-selection)
add 35 CRUD cases plus two transactions to the deployment registry.
The 37 ordinary candidates check 53 published command-start events,
including six groups in an ordered batch, cursor continuation, strict
errors and both transaction outcomes. Four cases require explicit
server parameters and have no deployment check.

The focused `api-programs` checks include three bootstraps. MongoDB
8.0.38 passed 40 histories and 230 steps in 7.374 s. Memory passed
40 histories and 230 steps in 1.057 s. Durable passed 40 histories
and 230 steps in 1.041 s. These results cover one declaration at a
time on a single client. They leave pooled use and other API options
open.

### Initial Stable API handshakes

Tree `84281ab63626` used contract `abb23fea251c9d2a`, the verified
source inventory and 1,048 passing offline tests. The [API peer](mongo80/api_peer.py)
passed six initial handshake declarations and four guarded helper
cases. The 41 versioned source links now identify 37 ordinary
deployment histories and four synthetic cases. Test commands,
version 2 and the two injected ping failures make no server claim.

- MongoDB 8.0.38 passed six ping histories (11 steps, 0.945 s)
  and six compression histories (93 steps, 1.107 s).
- Memory passed six ping histories (11 steps, 0.171 s) and six
  compression histories (93 steps, 0.249 s).
- Durable passed six ping histories (11 steps, 0.123 s) and six
  compression histories (93 steps, 0.222 s).
- The local suite passed 714 calls. The driver peers passed 71 of
  75 cases. The outstanding flags and ordered split obligations
  remain mandatory. Pooled handshakes still require their own model.

### Command callback lifetime and pairing

The [monitoring model](interface.md#command-callbacks) on tree
`901f7ece4f5f` used contract `00239f29fc7b98d5`. Source extraction
and 1,053 offline tests passed. The two `apm` histories require
24 calls, including creation, copying, release and clearing of the
callback table. The coverage matrix tracks 148 nested observations
across all 33 command getters. It tracks 383 public declarations
with at least one obligation, of 769 reachable declarations.

MongoDB 8.0.38 passed both histories and 24 steps in 0.917 s.
Memory passed both and 24 steps in 0.192 s. Durable passed both
and 24 steps in 0.083 s. The schedules distinguish an individual
write error from a failed command and correlate connection ids with
an explicit hello. Topology events and pooled callbacks remain open.

### Published monitored reads

Contract `2a5fb4dadf045aca` on tree `c53d72fed491` passed source
verification and 1,057 offline checks. The six new
[monitored read histories](interface.md#command-callbacks) include
a split cursor, primary key projection, bounded sorting, a generated
identifier and rejected logical filters. The published earlier-server
case remains version-gated.

In the `monitored-reads` suite MongoDB 8.0.38 passed six histories
and 62 steps in 0.990 s. Memory passed six and 62 in 0.149 s. Durable
passed six and 62 in 0.172 s. The specific numeric error for the
malformed filter and access paths under other sorts remain open.

### Monitoring privacy and retry callbacks

Tree `000c6606d33e`, contract `14b6f1486ac270f3`, passed source
verification and 1,062 offline checks. The real C driver passed nine
[visibility cases](interface.md#private-monitoring-peers), one
write concern retry, nine commit programs and ten API programs on
private peers. The first draft at `fbf935060` incorrectly required
one connection after a shutdown error. The pinned discovery and
driver sources require a new connection. The amended history checks
both handshakes and the connection ids. The retry preserves its
logical write and releases the session.

All 16 ordinary 8.0 cases in the published command monitoring family
now have specific assertions linked to histories. Six run against
deployments and ten require synthetic peers. The latter do not
exercise server authentication, failpoints or server reply generation.
Six additional cases have other version or profile gates.

### Initial handshake metadata

Tree `6d77f3ede79c`, contract `67c5ecb578179948`, passed source
verification and 1,068 offline checks. All 2,047 digests reproduced.
Five of eight private [metadata cases](interface.md#handshake-metadata)
passed with libmongoc 2.6.1. The published two-ping sequence kept its
connection. Appending before connect, repeating a wrapper, rejecting
invalid fields and enforcing the UTF-8 length limit also passed.

Three driver obligations failed. A late name succeeded, a version slot
disappeared and a new pairing of existing name and version was skipped.
All three remain mandatory. This is a driver report only. No server
compatibility verdict follows from it.

### Collection management

Tree `0ce6b85e8ea6`, contract `632f251715607148`, passed 1,073
offline checks and source verification. All nine [published programs](interface.md#published-collection-management)
have deployment witnesses. The replica setup adds one history.
The general conversion diagnostic now requires a named violations
array on a real conversion. The C case also fixes the two identifiers
in their published order.

MongoDB 8.0.38 passed 10 histories and 47 steps in 3.921 s for
`collection-management` and six histories and 70 steps in 3.363 s
for `index-conversion`. Memory passed 10 and 47 in 0.521 s plus five
and 55 in 0.149 s. It excludes persistence. Durable passed 10 and 47
in 0.299 s plus six and 70 in 0.258 s including the restart check.

### Self-managed search index rejections

Tree `3b219af566ed`, contract `b88cf65f5893fe6b`, passed 1,075
offline checks and source verification. The 13 [index-management
examples](interface.md#hosted-search-indexes-on-a-self-managed-replica)
resolve to nine C histories. Each checks the selected namespace and
the assembled command. The full `search-indexes` suite includes
additional option cases, raw requests and replica setup. MongoDB
8.0.38 passed 41 histories and 144 steps in 1.945 s. Memory passed
41 and 144 in 0.574 s. Durable passed 41 and 144 in 0.668 s. Hosted
execution and search results remain outside this profile.

### GridFS literal file identity

Tree `2c61916403c6`, contract `f52f1d63fe9eae54`, passed 1,080
offline checks and source verification including the matching GridFS
examples in the pinned driver and specification sources. The six
[identifier histories](interface.md#literal-gridfs-identifiers) check
both collections. Four use C bucket operations. Two use single updates
for the published rename operation. A bucket-level error on rename
remains open because the C driver has no corresponding method.

MongoDB 8.0.38 passed all six histories and 48 steps in 1.008 s.
Memory passed six and 48 in 0.256 s. Durable passed six and 48 in
0.181 s. The source ledger now links 330 of 910 ordinary cases to
specific assertions and four conditional cases to protected peers.

### Published causal writes

Tree `d67f127e0340`, contract `0791259558e4e937`, passed source
verification and 1,084 offline checks. The 18 [published programs](interface.md#published-causal-writes)
exercise all ten write commands in the pinned causal allowlist.
Restoring the former command scopes in a separate offline export
reproduced the complete preceding 2,056-history manifest. No previous
input or result predicate changed.

The `causal-programs` suite adds replica setup. MongoDB 8.0.38 passed
19 histories and 259 steps in 1.960 s. Memory passed 19 and 259 in
0.489 s. Durable passed 19 and 259 in 0.500 s. The optional plural
index helper is still absent. Its command is checked through the
wildcard. The ledger now links 348 of the 910 ordinary candidates.

## 5. Release audit

At `fe296e2d498a2193` all 641 extracted field-table rows have roles.
There are 92 arguments, five forms of one argument, 437 candidate option
paths and 107 output fields. Only 106 option paths have a generated
witness. The review retained the original cells and evidence locations.
All 155 offline checks passed and source extraction was reproducible.
This classification does not cover fields outside recognized tables.

### Full checkpoint at `7bd600086b66a24e`

The [matrix](coverage.md) recorded 465 mandatory rules, 52 partial
commands, 51 partial C entry points and 154 witnessed option paths.
Eighty of 271 operator pages had a cited rule. The offline gate passed
202 tests and reproduced the inventory from 660 pinned documents and
libmongoc 2.6.1.

| Target | Histories passed | Mandatory steps passed | Run time including startup | Status |
|---|---:|---:|---:|---|
| Mako memory | 329/329 | 2,980/2,980 | 16.5 s | source review |
| Mako durable | 336/336 | 3,038/3,038 | 17.9 s | source review |
| MongoDB 8.0.38 source check | 335/336 | 3,037/3,038 | 44.4 s | failed `capped.exempt` |

Durations exclude compilation, downloads and offline checks. Memory
omits seven recovery histories. The three separate source questions
`api.required`, `diagnostic.host_scope` and `metadata.sparse` remain
open. The mandatory capped collection exemption is preserved. These
results leave the release gate open.

### Full checkpoint at `fcc1cd51ceaafe4a`

The [matrix](coverage.md) recorded 508 mandatory rules, 52 partially
covered commands, 61 partial C entry points, 185 witnessed option paths
and 81 operator pages with citations. All 226 offline tests passed and
the inventory reproduced from 664 pinned documents and libmongoc 2.6.1.

| Target | Histories passed | Mandatory steps passed | Run time including startup | Status |
|---|---:|---:|---:|---|
| Mako memory | 384/384 | 3,288/3,288 | 16.5 s | source review |
| Mako durable | 392/392 | 3,360/3,360 | 17.2 s | source review |
| MongoDB 8.0.38 source check | 391/392 | 3,359/3,360 | 43.2 s | failed `capped.exempt` |

The memory profile omits eight recovery histories. Durations exclude
compilation, downloads and offline checks. The four separate reviews
`api.required`, `diagnostic.host_scope`, `metadata.sparse` and
`merge.inert_accept` remain open. The mandatory capped exemption is
still required even during review.

### Full checkpoint at `ca24ef1a534f2eae`

The [matrix](coverage.md) records 581 mandatory rules. Of 161 command
pages, 55 have a required success, three have rejection witnesses only,
100 lack a raw case and three describe removed commands. The contract
has partial cases for 62 C entry points, 202 of 437 candidate option
paths and citations to 86 of 271 operator pages. All 269 offline tests
passed. The source gate verified 695 documents and libmongoc 2.6.1.

| Target | Histories passed | Mandatory steps passed | Run time including startup | Status |
|---|---:|---:|---:|---|
| Mako memory | 447/447 | 3,753/3,753 | 18.9 s | source review |
| Mako durable | 458/458 | 3,879/3,879 | 19.1 s | source review |
| MongoDB 8.0.38 source check | 454/458 | 3,869/3,879 | 64.4 s | failed two mandatory rules |

The unique inventory has 449 histories and 3,843 steps. Each full
run added nine replica setups with four steps each. Memory omits
eleven recovery histories. Durations exclude source verification,
offline tests and builds. The independent check failed one
`capped.exempt` assertion and three `explain.output` assertions.
Six later steps were skipped because their histories stopped at the
first failed assertion. The remaining seven source questions are
`api.required`, `defaults.omission`, `diagnostic.host_scope`,
`merge.inert_accept`, `metadata.sparse`, `view.natural` and
`view.single_accept`. No command has a completeness claim.

### Full checkpoint at `9f7c768c2476b9a5`

The [matrix](coverage.md) counts 481 unique histories, 4,217 steps
and 657 mandatory rules. Of 161 command pages, 79 have a required
success, three have only rejection cases, 76 lack raw histories and
three cover removed commands. There are partial cases for 63 C entry
points and 290 of 437 candidate option paths. The rules cite 88 of
271 operator pages. The 308 offline tests and source reproduction
from 748 documents and libmongoc 2.6.1 passed.

| Target | Histories passed | Mandatory steps passed | Run time including startup | Status |
|---|---:|---:|---:|---|
| Mako memory | 476/476 | 4,078/4,078 | 23.4 s | source review |
| Mako durable | 490/490 | 4,253/4,253 | 22.4 s | source review |
| MongoDB 8.0.38 source check | 485/490 | 4,242/4,253 | 90.9 s | failed three mandatory rules |

Runs add nine four-step replica setups. Memory excludes 14 recovery
histories. Timings exclude source verification, builds and offline tests.
The independent check failed `backup.all` once, `capped.exempt` once
and `explain.output` three times. Six further steps were skipped by
the stop-on-first-failure rule in each affected history. The eight
separate questions are `api.required`, `cache.version`,
`defaults.omission`, `diagnostic.host_scope`, `merge.inert_accept`,
`metadata.sparse`, `view.natural` and `view.single_accept`.

### Command scope and session selector checkpoint

Spec `5277278ff092aa09` has 497 unique histories, 4,357 steps and
678 mandatory rules. Of 161 pages, 83 have a required successful
command response, three have only rejections, 72 lack a raw history
and three describe removals. The [matrix](coverage.md) separates
those counts from 16 explicit notices about scope and deprecation.
The source gate verified 757 documents and libmongoc 2.6.1. All
322 offline tests passed. Cases exercise 63 C APIs and 297 option
paths, and cite 91 of 271 operator pages.

| Target | Histories passed | Mandatory steps passed | Run time including startup | Status |
|---|---:|---:|---:|---|
| Mako memory | 505/505 | 4,261/4,261 | 24.7 s | source review |
| Mako durable | 521/521 | 4,453/4,453 | 22.5 s | source review |
| MongoDB 8.0.38 source check | 514/521 | 4,435/4,453 | 119.8 s | failed five mandatory rules |

Memory excluded 15 recovery histories and added 23 replica setups.
Durable runs added 24 setups. Times exclude builds and the offline
gate. The independent source check failed `session.pattern` and
`client.session_pattern` once each in addition to the five failures
recorded at the previous checkpoint. Eleven later steps did not run.
The eight separate documentary questions remain open.

### MQL role audit

Spec `1d6a5bbf0f1c9282` extends the 271-page operator inventory by 17
expression pages and 32 window pages in other manual directories.
Of 317 declarations and 314 typed index references, 311 match
in both name and role. Six declarations lack a typed index reference.
Three pipeline references lack a matching declaration. Four source
pages have no directive. The [matrix](coverage.md#operator-pages)
lists all of these records. For example, the expression declaration
for `$vectorSearch` cannot satisfy the pipeline reference.
The source gate verified 840 documents and libmongoc 2.6.1. All
330 offline tests passed. The audit adds no endpoint checks.

### Window and expression checkpoint

At `795d10d70b79e503` the [matrix](coverage.md) covers 556 unique
histories, 4,643 steps and 800 mandatory rules. The rules cite 176 of
320 operator pages. The command and option counts remain unchanged
at 83 with a required success, three with rejections only, 72 without
a raw history and three removed, with 297 of 437 candidate options
witnessed. There are partial histories for 63 C entry points. All
366 offline tests and the source check passed.

| Target | Histories passed | Mandatory steps passed | Run time including startup | Status |
|---|---:|---:|---:|---|
| Mako memory | 564/564 | 4,547/4,547 | 26.3 s | source review |
| Mako durable | 580/580 | 4,739/4,739 | 25.7 s | source review |
| MongoDB 8.0.38 source check | 563/580 | 4,694/4,739 | 123.8 s | failed nine mandatory rules |

Memory excluded 15 recovery histories and added 23 replica setups.
Durable runs added 24 setups. Times exclude builds and the offline
gate. The independent check failed 17 assertions, with 28 later
steps skipped. Of these failures, three involve object access, five
involve numeric precision, two involve empty arrays and seven involve
the prior capped scan, explain, current operation and session rules.
The eight additional documentary questions remain open.

### Authenticated replica and administration checkpoint

Spec `9fee23a05f1baf09` has 602 unique histories, 5,266 steps and 853
mandatory rules. All 387 offline tests passed. Re-extraction verified
897 documents and libmongoc 2.6.1. The [matrix](coverage.md) includes
the private TLS replica with multiple authenticated clients. Of 161
command pages, 88 have a required success, three have rejection cases
only, 67 have no raw history and three were removed. The suite exercises
305 of 437 candidate options and 64 C functions. The rules cite 176
of 320 operator pages.

| Target | Histories passed | Mandatory steps passed | Time including startup | Status |
|---|---:|---:|---:|---|
| Mako memory | 636/636 | 5,241/5,241 | 38.3 s | source review |
| Mako durable | 656/656 | 5,450/5,450 | 34.5 s | source review |
| MongoDB 8.0.38 source check | 626/656 | 5,347/5,450 | 194.2 s | failed 14 mandatory rules |

Memory omitted 17 recovery histories and added 51 replica setups.
Persistent targets added 54 setups. Times exclude compilation and the
offline gate. The independent source check failed 30 assertions and
skipped 73 subsequent steps. Four of the failures concern unrelated
cursors, six concern profiler replies and three concern unblocking.
The previous 17 failures remain. Eleven additional source questions
cover 26 separate checks on persistent targets.

### Clocks and projections checkpoint

Spec `4deb28478c140f26` has 653 unique histories, 5,703 steps and
913 mandatory rules. All 424 offline tests passed. Source verification
covered 913 documents and libmongoc 2.6.1. The [matrix](coverage.md)
shows 90 command pages with a required success, three with only rejection
examples, 65 without a raw example and three removed. Of the 65, 40
belong to the sharding category. Witnesses cover 305 of 437 candidate
option paths and 64 C entry points. The rules cite 180 of 320 operator
pages. These are counts of examples and sources.

| Target | Histories passed | Mandatory steps passed | Time including startup | Status |
|---|---:|---:|---:|---|
| Mako memory | 711/711 | 5,762/5,762 | 150.0 s | source review |
| Mako durable | 733/733 | 5,981/5,981 | 145.9 s | source review |
| MongoDB 8.0.38 source check | 700/733 | 5,874/5,981 | 261.6 s | failed 16 mandatory rules |

Memory excluded 18 restart histories and included 76 extra setups.
Persistent runs included 80 extra setups. The durations exclude compilation
and the offline gate. The independent check failed 33 assertions and
skipped 74 subsequent steps. Each failure maps to a registered mandatory
review. Three failures concern cluster parameter changes. The other 30
remain in the previous checkpoint's categories. Thirteen additional
source questions account for 37 checks on persistent targets. Neither
kind of open question permits a clean verdict.

### Routing and redistribution checkpoint

Spec `b05af77d61662464` contains 740 unique histories, 6,537 steps
and 1,033 mandatory rules. All 479 offline tests passed. Re-extraction
verified 997 documents and libmongoc 2.6.1. At this checkpoint 116
command pages have a required success, seven have rejection examples
only, 35 lack raw histories and three are removed. Cases supply 344 of
437 candidate options and exercise 64 C entry points. Rules cite 191
of 320 operator pages. Each report records the harness digest separately.
All three runs used harness `c3b90b68b97a4e0` on the frozen Git tree
from `e804b810b`.

| Target | Histories passed | Mandatory steps passed | Time including startup | Status |
|---|---:|---:|---:|---|
| Mako memory | 826/826 | 6,820/6,820 | 300.249 s | source review |
| Mako durable | 848/848 | 7,039/7,039 | 300.198 s | source review |
| MongoDB 8.0.38 source check | 808/848 | 6,892/7,039 | 966.493 s | failed 22 mandatory rules |

Memory excluded 18 restart histories and added 104 setups. Persistent
targets added 108 setups. The independent source check failed 40
assertions and skipped 107 subsequent steps. All failures have registered
reviews. Seven concern the router, chunk size, hashed selectors or
resharding collation. The previous 33 remain. Twenty-three mandatory
rules are under review, including the zone prerequisite. Fourteen
additional questions cover 40 checks on persistent targets.
Durations exclude builds and the offline gate.

### Text, BSON and calendar checkpoint

Spec `7b05dae977c602d9` contains 943 unique histories, 7,387 steps
and 1,168 mandatory rules. All 549 offline tests passed. Re-extraction
verified 1,025 documents and libmongoc 2.6.1. The matrix identifies
118 command pages with a required success, 11 with rejections alone,
one with other checks, 28 without raw histories and three removed.
Inputs exercise 351 of 437 candidate options, 80 of 92 argument rows
and 64 C entry points. Rules cite 246 of 320 operator pages.
The frozen tree `cfced0fd22be` from `732c180db` used harness
`e2360a11259393f`. The timing includes deployment startup and excludes
builds and the offline gate.

| Target | Histories passed | Mandatory steps passed | Time | Status |
|---|---:|---:|---:|---|
| Mako memory | 1,037/1,037 | 7,738/7,738 | 300.278 s | source review |
| Mako durable | 1,060/1,060 | 7,961/7,961 | 300.245 s | source review |
| MongoDB 8.0.38 source check | 992/1,060 | 7,758/7,961 | 682.048 s | failed 32 mandatory rules |

Memory excluded 19 recovery histories and added 113 setup histories.
Persistent targets added 117 setups. The independent run failed 68
assertions under registered source reviews and skipped 135 subsequent
steps. No deployment was blocked. The zone prerequisite remains under
review despite passing. Together these account for 33 mandatory reviews.
Seventeen separate source questions cover 43 checks on persistent
targets. These numbers precede the statistical reductions work.

### Statistics and graph checkpoint

Spec `2238ec6d7be57e66` has 1,018 distinct histories, 7,668 steps
and 1,231 mandatory rules. All 576 offline tests passed. Re-extraction
verified 1,049 documents and libmongoc 2.6.1. Rules cite 272 of 320
operator pages. Of 161 command pages, 118 have required successes,
11 only rejections, one other checks, 28 no raw example and three
are removed. Inputs cover 351 of 437 candidate options, 80 of 92
argument rows and 64 C entry points. The frozen tree `625cec1509a3`
from `bdf1531cf` used harness `655375dca01ba25`.

| Target | Histories passed | Mandatory steps passed | Time | Status |
|---|---:|---:|---:|---|
| Mako memory | 1,112/1,112 | 8,019/8,019 | 300.273 s | source review |
| Mako durable | 1,135/1,135 | 8,242/8,242 | 300.251 s | source review |
| MongoDB 8.0.38 source check | 1,056/1,135 | 8,020/8,242 | 333.637 s | failed 40 mandatory rules |

Memory excluded 19 recovery histories and added 113 setups across
167 deployments. Each persistent run included 117 extra setups across
176 deployments. No deployment was blocked. The independent check
failed 79 assertions under registered reviews and skipped 143 steps.
The zone prerequisite remains under review despite passing. In total
41 mandatory rules await clarification and a further 18 questions cover
44 checks on persistent targets.

Times include startup and exclude builds and the offline gate. Scheduling
private routers alongside the remaining profiles allowed the three long
clocks to overlap. The independent run's longest groups included two
unshards, collation validation and the scheduled redistribution, each
over 333 seconds. A separate early-commit history occupied 303.598
seconds of its own deployment. The previous independent checkpoint
took 682.048 seconds with a different case inventory. These measurements
precede recursive redaction and random sampling.

### Schema, text and geospatial checkpoint

Commit `5bfb687b7`, frozen tree `cd5c21665642`, contract
`76cc5e3c358eb424` and harness `943f179854f5c58` cover through
proximity and the operator notice inventory. The gate passed 612
offline tests and verified 1,092 documents and libmongoc 2.6.1.
There are 1,100 distinct histories, 8,208 steps and 1,322 mandatory
rules. Of 161 command pages, 118 have a required success, 11 only
rejections, one other checks, 28 no raw example and three were removed.
There are 361 of 437 candidate options and 80 of 92 command argument
rows with witnesses, plus 64 C entry points. Rules cite 305 of 320
operator pages. Eleven operator pages carry scope or deprecation
notices independently of their citation counts.

- Mako memory passed 1,190/1,190 histories and 8,489/8,489 mandatory
  steps in 300.272 s across 167 deployments. There were 113 added
  setups and 23 excluded recovery histories. Status 3 for review.
- Mako durable passed 1,217/1,217 histories and 8,782/8,782 mandatory
  steps in 300.217 s across 176 deployments with 117 added setups.
  Status 3 for review.
- MongoDB 8.0.38 passed 1,132/1,217 histories and 8,552/8,782 mandatory
  steps in 333.618 s across 176 deployments with 117 added setups.
  Status 1 for 85 failed assertions on 46 mandatory rules. These
  failures skipped 145 subsequent steps.

Times include deployment startup and exclude builds and the offline
gate. No deployment was blocked. The zone prerequisite remains under
review despite passing. In total 47 mandatory rules await clarification
and a further 18 questions cover 44 persistent checks. The checkpoint
precedes reciprocal rank fusion.

### Sessions and sampling checkpoint

Commit `67c23e860` froze tree `c009d2e836c4`, spec `a8055f07a07606ea`
and harness `39970535d6bb015`. The gate passed 642 offline tests.
Re-extraction verified 1,123 documents and libmongoc 2.6.1. There
are 1,161 distinct histories, 8,562 steps and 1,377 mandatory rules.
Of 161 command pages, 119 have a required success, 14 have rejections
alone, one has other checks, 24 have no raw example and three were
removed. Witnesses touch 367 of 437 candidate options, 84 of 92
argument rows and 64 C entry points. Rules cite 310 of 320 operator
pages. These counts precede the hashed index examples.

- Mako memory passed 1,252/1,252 histories and 8,835/8,835 steps
  in 300.290 s across 171 deployments. Its plan excludes 24 restart
  histories and adds 115 setup histories. Status 3 for review.
- Mako durable passed 1,280/1,280 histories and 9,140/9,140 steps
  in 300.237 s across 180 deployments with 119 extra setups.
  Status 3 for review.
- Independent 8.0.38 validation passed 1,183/1,280 histories and
  8,884/9,140 steps in 347.934 s across 180 deployments with 119
  extra setups. Status 1 for 97 failed assertions on 50 mandatory
  rules. These failures skipped 159 later steps.

Timing includes startup and excludes builds and the offline gate.
No deployment was blocked. Every failed assertion has a mandatory
review, with new items for the rank fusion stage and driver call,
catalog balance and the rate in off mode. Including the zone
prerequisite, 51 mandatory rules need clarification. Another 19
source questions cover 45 checks on persistent deployments.

### Operator and scripting checkpoint

Commit `26bdd1caf` froze tree `08520a44958b`, contract `f70e6ab7fb42994d`
and harness `cb6939c8d3015f6`. Source verification checked 1,142
documents and libmongoc 2.6.1. The offline gate passed 685 tests.
The plan has 1,272 distinct histories, 9,095 steps and 1,432 mandatory
rules. Across 161 command pages there are 120 with a required success,
14 with rejections alone, one with other checks, 23 without a raw
example and three removed. Witnesses touch 382 of 437 candidate
options, 85 of 92 arguments and 64 public C functions.

Rules cite 318 of 320 operator pages. The separate syntax audit finds
314 of 320 role and symbol pairs on a successful raw input and 319 in
a required C command event. Five stages have rejection cases only.
The remaining expression declaration conflicts with the stage role
of `$vectorSearch`. The [driver workloads](mongo80/operator_clients.py)
exercise both forms of a pipeline, ordered filter results, array
changes, upsert effects and diagnostic command cursors. The focused
suite passed 27 histories and 219 steps on memory, 27 and 219 on
durable storage and 27 and 219 during independent 8.0 validation.

- Mako memory passed 1,362/1,362 histories and 9,362/9,362 steps
  in 300.278 s across 173 deployments. This includes 115 extra
  setups and excludes 25 restart histories. Status 3 for review.
- Mako durable passed 1,391/1,391 histories and 9,673/9,673 steps
  in 300.206 s across 182 deployments with 119 extra setups.
  Status 3 for review.
- Independent 8.0.38 validation passed 1,294/1,391 histories and
  9,417/9,673 steps in 352.749 s across 182 deployments with 119
  extra setups. Status 1 for 97 failed assertions on 50 mandatory
  rules. These failures skipped 159 later steps.

Times include startup and exclude builds and the offline gate. No
deployment was blocked. The 51 mandatory reviews include the zone
prerequisite. Another 20 source questions cover 47 checks on persistent
deployments. This checkpoint precedes node maintenance.

### Maintenance and three-voter checkpoint

Commit `646b6a64b` froze tree `0957d880e132`, contract `43aff5a85704e6c1`
and harness `d4f4e17ef18702e`. Source verification covered 1,155
documents and libmongoc 2.6.1. The offline gate passed 708 tests.
The plan has 1,292 distinct histories, 9,315 steps and 1,469 mandatory
rules. Of 161 command pages, 125 have required success, 15 have
rejections alone, one has other checks, 17 lack a raw example and
three were removed. Witnesses touch 391 of 437 candidate options,
88 of 92 arguments and 64 C functions. The operator reference count
remains 318 of 320.

- Mako memory passed 1,376/1,376 histories and 9,515/9,515 steps
  in 300.274 s across 181 deployments with 116 extra setups. It
  excludes 32 histories requiring persistent storage, including the
  three-voter deployment. Status 3 for review.
- Mako durable passed 1,414/1,414 histories and 9,917/9,917 steps
  in 300.223 s across 195 deployments with 122 extra setups.
  Status 3 for review.
- Independent 8.0.38 validation passed 1,316/1,414 histories and
  9,659/9,917 steps in 462.283 s across 195 deployments with 122
  extra setups. Status 1 for 98 failed assertions on 51 mandatory
  rules. These failures skipped 160 subsequent steps.

Times include startup and exclude builds and the offline gate. No
deployment was blocked. Including the zone prerequisite, 52 mandatory
rules need source review. Another 20 source questions cover 47
persistent checks. This checkpoint includes discovery, controlled
handoff and secondary recovery. The live quorum cases came later.

### Files and quorum changes checkpoint

Commit `22692eec8`, tree `94b3040dd0de`, used contract
`d6aa2bc6cebc7e91` and harness `7e9287ec6a1b4c6`. This frozen
checkpoint includes live quorum updates, GridFS, version confirmation,
outgoing connection requests and log rotation. Certificate rotation
is a subsequent focused result. All 732 offline tests passed and source
verification covered 1,171 documents plus libmongoc 2.6.1.

There were 1,316 distinct histories, 9,741 steps, 1,513 mandatory
rules and 76 exercised C entry points. Of 161 command pages, 130 had
a required success, 14 had only rejections, one had other outcomes,
13 lacked raw histories and three were removed. Requests exercised
394 of 437 option paths and 89 of 92 argument rows. Cited operator
pages remained at 318 of 320.

| Independent target | Histories passed | Mandatory steps passed | Deployments | Run time with startup | Verdict |
|---|---:|---:|---:|---:|---|
| Mako memory | 1,399 / 1,399 | 9,886 / 9,886 | 196 | 300.260 s | Source review |
| Mako durable | 1,442 / 1,442 | 10,367 / 10,367 | 212 | 300.205 s | Source review |
| MongoDB 8.0.38 | 1,342 / 1,442 | 10,105 / 10,367 | 212 | 401.166 s | Failed |

Memory excluded 35 histories and repeated 118 setup histories.
Persistent runs repeated 126 setups. Nothing was blocked.
Independent 8.0 validation failed 100 steps on 52 of 53 reviewed
mandatory rules and skipped 162 dependent steps. All failures were
within the recorded review set. A further 20 source questions have
separate predicates. Passing the mandatory steps does not clear either
kind of review. No complete 8.0 compatibility claim is warranted.

### Operations and measurements checkpoint

Frozen commit `3497b38c1`, tree `095dd802c8f9`, used contract
`074f7ef9521df1e4` and harness `1fcfe0aa6d0e182`. All 769 offline
tests passed. Re-extraction verified 1,208 source documents plus
libmongoc 2.6.1. This checkpoint includes certificate replacement,
controlled shutdown, audit restrictions and the time series schedules,
including typed C cursor continuation. Clustered collection checks
were added subsequently.

There were 1,377 distinct histories, 10,018 steps, 1,565 mandatory
rules and 76 exercised C entry points. Of 161 command pages, 131
had a required success, 17 had only rejections, two had other
outcomes, eight lacked a raw history and three were removed.
Requests exercised 410 of 437 option paths and 91 of 92 argument
rows. Rules cited 318 of 320 operator pages.

| Independent target | Histories passed | Mandatory steps passed | Deployments | Run time with startup | Verdict |
|---|---:|---:|---:|---:|---|
| Mako memory | 1,458 / 1,458 | 10,153 / 10,153 | 209 | 300.286 s | Source review |
| Mako durable | 1,503 / 1,503 | 10,644 / 10,644 | 226 | 300.224 s | Source review |
| MongoDB 8.0.38 | 1,403 / 1,503 | 10,382 / 10,644 | 226 | 461.243 s | Failed |

Memory omitted 37 histories and repeated 118 setups. Persistent runs
repeated 126 setups. No deployment was blocked. The independent
8.0.38 run failed 100 steps on 52 of 53 mandatory rules under review,
skipping 162 dependent steps. All failures were within the recorded
review set. A further 20 source questions apply across the persistent
profiles. Neither type of open review permits a release.

### Collection options and routing checkpoint

Frozen commit `8c1964edc`, tree `bcb4e6ac1659`, used contract
`311b9d6fb26c4bdb` and harness `335fe468bf83bd1`. All 797 offline
checks passed. Re-extraction verified 1,237 documents and libmongoc
2.6.1. The encrypted metadata and logout cases are subsequent work.

There were 1,469 distinct histories, 10,568 steps, 1,622 mandatory
rules and 77 exercised C entry points. Of 161 command pages, 131 had
a required success, 17 had only rejections, two had other outcomes,
eight lacked a raw history and three were removed. Requests exercised
434 of 437 option paths and 91 of 92 argument rows. Rules cited 318
of 320 operator pages.

| Independent target | Histories passed | Mandatory steps passed | Deployments | Run time with startup | Verdict |
|---|---:|---:|---:|---:|---|
| Mako memory | 1,549 / 1,549 | 10,665 / 10,665 | 212 | 300.291 s | Source review |
| Mako durable | 1,598 / 1,598 | 11,218 / 11,218 | 229 | 303.600 s | Source review |
| MongoDB 8.0.38 | 1,493 / 1,598 | 10,922 / 11,218 | 229 | 465.677 s | Failed |

Memory omitted 41 histories and repeated 121 setups. Persistent runs
repeated 129 setups. No deployment was blocked. The independent 8.0.38
check failed 105 steps on 55 of the 56 mandatory rules under review
and skipped 191 dependent steps. Every failure fell within the
recorded review set. A further 20 distinct source questions applied
to persistent profiles. Both classes of review block release.

### Identity and shared field checkpoint

Frozen commit `eb29a33aa`, tree `e78363f03fa6`, used contract
`8b96e3c9a8e774d5` and harness `85aae3ed059b364`. All 821 offline
checks passed. Re-extraction verified 1,252 documents and libmongoc
2.6.1. Collection method calls are subsequent work.

The model generated 1,499 distinct histories and 10,733 steps from
1,647 mandatory rules. It exercised 77 C entry points and cited 318
of 320 operator pages. Of 161 command pages, 135 had a required success,
18 had only rejections, two had other outcomes, three lacked a raw
history and three were removed. Every recognized argument and option
row had an input checked against its modeled type (92 and 461 rows).
The ledger separately classified 138 result rows, five variants and
five helper parameters. There were 44 pages without a recognized field
table. Table coverage says nothing about semantics or unlisted fields.

| Independent target | Histories passed | Mandatory steps passed | Deployments | Run time with startup | Verdict |
|---|---:|---:|---:|---:|---|
| Mako memory | 1,579 / 1,579 | 10,830 / 10,830 | 222 | 300.293 s | Source review |
| Mako durable | 1,628 / 1,628 | 11,383 / 11,383 | 239 | 302.948 s | Source review |
| MongoDB 8.0.38 | 1,521 / 1,628 | 11,082 / 11,383 | 239 | 481.604 s | Failed |

Memory excluded 41 histories and repeated 121 setups. Persistent runs
repeated 129 setups. No deployment was blocked. The independent 8.0.38
check failed 107 steps on 57 of 59 mandatory rules under review and
skipped 194 dependent steps. No failure fell outside those reviews.
There were also 20 distinct source questions across persistent profiles.
Both types of unresolved review prevent release.

### Shard key measurements and restricted administration

The shard-analysis contract `214190ea425795f2` uses a pinned shell
as the client of the [documented method](interface.md#candidate-shard-key-measurements).
Re-extraction verified 1,255 documents and libmongoc 2.6.1. Ten calls
cover full-population size and rate, frequency ties, a short result,
unsupported indexes, standalone rejection and invalid sampling options.
All 827 offline checks passed. Each independent run passed 11 histories
and 44 steps including replica setup.

Mako computes the metrics in one read snapshot with a bounded list of
top values. This implementation supports one simple ascending field,
a full population and distribution disabled. Oversize key reporting,
partial samples, adjustable thresholds and router analysis remain open.
The insertion-order correlation calculation is a local implementation
choice. Only its category domain receives shell credit. Three Rust
tests cover frequency, correlation and both access grants on the same
namespace. Formatting and Clippy passed. The stricter access check from
8.0.40 is a deliberate restriction for earlier patches.

The [restricted administration](interface.md#restricted-administration)
contract `238ea349e657e01e` passed all 829 offline checks. Each target
independently passed four histories and 37 steps. Only rejection and
postconditions are covered. No internal operation with entries was
issued. This leaves one non-removed command page without a raw witness.
The published collection method alone cannot establish the
`analyzeShardKey` command's raw syntax.

### Additional request syntax, client identity and planner measurements

The [syntax ledger](inventory/syntax.jsonl) supplements field tables for
38 pages. All 104 selected input paths have typed witnesses. Three
other active pages have no usable raw template. Example documents
establish those specific forms only.

Prepared index conversion passed five histories and 55 steps in
memory. Both persistent profiles independently passed six histories
and 70 steps, including reopen after preparation and conversion.
C witnesses include write concern construction and command submission.
Discovery of a disposable account's mechanisms, foreign session access
denials and transaction comments passed four histories and 31 steps
on each target.

The [status projection](interface.md#status-sections-on-a-data-bearing-server)
contract `95fc52f72b04b3b6` passed all 846 offline checks. Source
re-extraction verified 1,258 documents and libmongoc 2.6.1. Each
target passed four histories and 26 steps. Three Rust tests cover
bucket boundaries, listener isolation and the effect of a real
two-index query on counters after a nested filter. Formatting and
Clippy passed. Mako records work in its row-based planner. It has no
slot-based planner. The replica section exposes selected membership
fields. Other server status fields remain open.

### Full checkpoint after additional status coverage

Frozen commit `6e9864650`, tree `356a687afa41`, used contract
`95fc52f72b04b3b6` and harness `e4d8374f8be5570`. Its 1,524 distinct
histories used 10,921 steps and 1,675 mandatory rules. They covered
parts of 79 C entry points. The extra per-target histories below
include repeated deployment setup.

| Target | Passing histories | Passing steps | Deployments | Seconds including startup | Verdict |
|---|---:|---:|---:|---:|---|
| In-memory adapter | 1,603 / 1,603 | 11,003 / 11,003 | 226 | 301.252 | Source review |
| Durable Mako | 1,653 / 1,653 | 11,571 / 11,571 | 243 | 312.766 | Source review |
| MongoDB 8.0.38 | 1,546 / 1,653 | 11,270 / 11,571 | 243 | 488.953 | Failed |

Memory excluded 42 histories and repeated 121 setups. Persistent
runs repeated 129 setups. No deployments were blocked. The 8.0.38
report identified 107 failing steps across 57 of the 59 mandatory
rules under review and skipped 194 dependent steps. Every failure
fell within a recorded review. There were 20 additional distinct
source questions in the persistent profiles. Release remains blocked.

### Follower maintenance and source selection

The [maintenance model](interface.md#maintenance-on-a-secondary)
`6026716565bb1622` passed 849 offline checks. Each persistent
target passed two histories and 30 steps including group bootstrap,
a release by a second client and replication while reads were unavailable.

The [source selection model](interface.md#requesting-the-primary-as-a-sync-source)
`0d5dafbb9a54175e` passed 851 offline checks. The initial durable run
failed `voter.sync_primary` at step 8. Mako now verifies the current
Raft leader and term with a reachable peer, and exposes the source
in both status locations. One Rust test, formatting and Clippy passed.
Each persistent target independently passed two histories and 21
steps. Selecting a different upstream follower still requires a
replication design change. The volatile adapter lacks Raft and is
inapplicable to these two suites.

### Wire compression and client preferences

The [OP_COMPRESSED model](interface.md#negotiated-message-compression)
`967aaec2a6368d40` passed 859 offline checks. The ten wire histories
include all preference permutations for Snappy, zlib and Zstandard,
each alone and an empty offer. Each target passed all 70 wire steps.

Contract `0f19b7226cbcdf8f` added six C histories, 93 C calls and five
additional public entry points. The [C checks](interface.md#libmongoc-compressor-configuration-and-transport)
require independently owned URI settings, correct offers on actual
connections, a warning for an unknown name, and the applicable codec
on the insert, find and getMore requests. They distinguish the pinned
legacy handshake from the Stable API declaration. Each target passed
the combined 16 histories and 163 steps. All 863 offline checks passed.
Re-extraction verified 1,260 documents and libmongoc 2.6.1.
The then-current inventory counted 84 public calls with partial witnesses
out of 677 declarations. The transitive header audit below supersedes
that denominator.
The driver build uses a dedicated compression-enabled cache. No target
response contributes to the expected offer, opcode or query result.

### Handshake exception and transitive C headers

The [handshake exception](interface.md#the-80-handshake-exception)
`c6360c9e655c6a0e` passed 867 offline checks. Each target passed
six histories and 18 steps. The six OP_QUERY greetings are counted
separately from OP_MSG commands.

Inventory `b9dd38d39544cb79` fixes the C entry point denominator.
The previous extractor saw 677 direct declarations. Following
transitive includes adds 82 and expanding GridFS macros adds ten.
The public include exposes 769 declarations. One more is present
only in the separate OpenSSL implementation header. The installed
header set exactly matched the 52 names extracted from CMake. A C11
compiler checked all 769 public function types and the pinned build
resolved 767 symbols. Its deprecated `mongoc_cursor_get_hint` and
`mongoc_cursor_set_hint` declarations lack corresponding exports.
The [driver audit](README.md#public-c-declarations) reproduces the
check. All 871 offline tests and source re-extraction passed. At this
checkpoint 84 entry points have actual call histories. No new
database behavior is inferred from the additional declarations.

### Server descriptions and advertised limits

The [single-endpoint model](interface.md#advertised-bounds-and-c-server-descriptions)
`c36cd8c52725274f` covers standalone, replica and router discovery.
All 875 offline tests and re-extraction passed. Each independent target
passed 11 histories and 225 steps, including replica and router setup.
The C adapter compiled with warnings as errors. The combined inventory
now has 97 of 769 public C declarations with a modeled call. Selection
and lifetime tests do not cover failover or pooling. Checking the
advertised bounds alone does not establish boundary enforcement.

### Ordered batches and maximum document size

The [capacity histories](interface.md#document-and-batch-boundaries)
in `52ee15c23f39e1af` passed all 880 offline checks and source
re-extraction. Memory and durable Mako both rejected the 100,001-item
request by closing the connection. Commit `308c0c922` returns a
command error before execution and keeps the socket available. The
three filtered Rust tests, formatting and Clippy passed. The 16 MiB
document, one-byte expansion and both batch histories passed on each
target. None of the three targets had a clean depth verdict. Each
passed 26 of 38 total steps. The six mandatory failures are tracked
by `capacity.depth_root` and `capacity.depth_excess`. A separate
8.0.38 run cannot decide the scope of the published storage limit.

### Stored depth profile

Revision `3b736f83d` applies the profile in contract `e7b97096ca902f1d`
to new and changed documents. The root and empty containers count.
A pre-existing deeper document can be trimmed or left untouched.
The wire decoder has a separate safety bound. This is a deliberate
constraint on writes that extend beyond the documented depth.
All 881 offline checks, source verification, four filtered Rust tests,
formatting and Clippy passed. Each Mako backend passed all 13 capacity
histories and 52 steps under source review. On 8.0.38 the ten depth
rejection checks remain unresolved with 32 of 52 steps passed.
The manual and C visitor support the selected interpretation. They do
not establish the point at which a particular server rejects a write.

### C insert batches without a server

The [driver-only model](interface.md#c-driver-batch-splitting)
`491ef91765ba20d3` has six rules and twelve precompiled cases.
All 889 offline checks and re-extraction passed. Harness
`7d99c54145d961de` ran the pinned C library in 8.166 seconds including
startup. Nine cases passed. They cover the 100,000 count, the byte
budget, exact multiples, a single item per request, error offsets,
an ordered error in the last batch and command-level denials.

The three failures are `ordered_first`, `ordered_middle` and
`ordered_at_100000`. Each sent a subsequent insert after an ordered
item error. The [driver specification](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/crud/crud.md#L1148-L1153)
requires termination. The C implementation
[marks the item failure](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/src/mongoc/mongoc-write-command.c#L511-L514)
and the [batch loop](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/src/mongoc/mongoc-write-command.c#L756-L775)
uses a separate stop flag on command failure. Keep `client.split_stop`
mandatory. The peer rejects the extra request without executing it.
This finding is confined to the pinned client.

### Wire, discovery and storage checkpoint

Frozen tree `dab41aaff1a7` at `3b736f83d` used contract
`e7b97096ca902f1d` and harness `103fef1c00f6c68e`. It has 1,570
distinct histories and 11,402 steps with 1,710 mandatory rules.
Repeated setup is counted in the individual runs.

| Independent run | Histories passed | Steps passed | Seconds | Result |
| --- | ---: | ---: | ---: | --- |
| Memory Mako | 1,647/1,647 | 11,449/11,449 | 306.851 | source review |
| Durable Mako | 1,701/1,701 | 12,068/12,068 | 317.667 | source review |
| MongoDB 8.0.38 | 1,582/1,701 | 11,743/12,068 | 489.084 | failed |

No histories were blocked. Memory excluded 44 persistence and
voting histories. There are 61 mandatory source reviews and 20
other source questions on persistent runs. Of the 119 failed steps
in the independent source check, 118 concern 59 mandatory reviews.
206 subsequent steps were skipped. The remaining failure was
`voter_sync_primary` step 12. A separate focused run of the
unchanged clause passed. The [selection parameter](https://www.mongodb.com/docs/v8.0/reference/parameters/#mongodb-parameter-param.maxNumSyncSourceChangesPerHour)
documents that oplog fetches trigger re-evaluation. The amended
[temporal rule](interface.md#requesting-the-primary-as-a-sync-source)
keeps both final postconditions, with a bounded wait on each read.
The [client-only checks](#c-insert-batches-without-a-server) have
separate results and contribute no steps to this checkpoint.

### Source selection review

The two bounded status checks in `f5da27ee255c0adf` require the
selected primary before and after the write. Durable passed both
histories and 21 steps. Two independent fresh 8.0.38 replica sets
returned different verdicts under that contract. One timed out on
the final secondary status check after 30 seconds. The other passed
all 21 steps. Neither status establishes continuity of the replication
connection, a precondition for retaining a temporary override.
`04917788ab8cda4a` registers `voter.sync_status` as a mandatory
review and retains both required observations. All 890 offline
checks passed, including invalid and nonconverging status sequences.

### Stable API settings and optional booleans

Contract `b5a0b29bcd46bf88` adds 15 modeled C entry points for an
inventory of 112. The [settings suite](interface.md#c-settings-and-owned-handles)
passed all three histories and 59 steps on each target. It includes
invalid names, an explicit false flag, independent copies, release
before first use and two monitored commands. All 894 offline checks,
source re-extraction and compilation of the C adapter passed.

### Local concern checks

The [settings run](interface.md#c-settings-and-owned-handles) at
`a601b4268aa40aeb` passed six histories and 285 calls per target.
The inventory includes 151 public C functions. The
[local-only invocation](README.md#driver-tests-without-a-database)
checked 257 calls in five histories without a client connection.
The full synthetic batch run still recorded its three ordered errors.
All 899 offline tests and source verification passed. The C adapter
isolates the two deprecated hedge accessor calls when compiling with
warnings as errors. This result covers local metadata only.

### Settings inheritance and combined commands

The [owner model](interface.md#scope-and-concern-precedence)
`f6761bf6829f84f0` passed all 902 offline tests, source re-extraction
and ten histories with 574 steps per independent target. It covers
30 monitored commands on three kinds of handles, including output
collection reads. Six histories with 385 local C calls passed without
any connection. There are now explicit histories for 193 of 769 public
C declarations. The credential-free URI copy stays on the assigned
loopback endpoint.

### Exhaust cursors and awaitable discovery

The [response stream model](interface.md#op_msg-response-streams)
at `81cfb717ceff836b` passed 17 histories and 99 steps per independent
target. This includes ordinary and checksummed getMore, cancellation
of a bounded hello stream and driver iteration on a standalone,
a primary and a router. A live run need not exercise all legal handoffs.

The [synthetic C peer](interface.md#c-driver-stream-peer) at
`d0ac5c79f8ffcd90` checks all eight possible handoffs independently.
Each passed. The ninth check, `client.exhaust_flag`, failed because
libmongoc 2.6.1 supplied bit 16 on find. That requirement stays open.
The write suite passed nine of twelve cases, with the same three
`client.split_stop` issues. The local suite passed all 385 calls.
All 913 offline tests passed and verification reproduced the
inventory from 1,261 documents and the pinned driver. Driver-only
results have no effect on a deployment verdict.

### Independent shard membership

Contract `88e4b28f436af44a` passed all 918 offline tests and source
verification with 1,262 documents. The [membership profile](interface.md#second-shard-membership)
passed three histories with 22 steps each on the memory backend,
durable Mako and a separate MongoDB 8.0 deployment. Seven focused
Rust tests passed including rejection of a nonempty candidate and a
peer with the wrong set name. Formatting and Clippy passed with the
existing vendored BSON lifetime warnings.

Mako uses reciprocal startup addresses on IPv4 loopback, one process
per replica set and distinct local directories. This first profile
excludes authentication, TLS and automatic discovery of new endpoints.
Membership is read from the authoritative config catalog. Placement
checks follow separately.

### Two-shard unsharded database placement

The [placement schedule](interface.md#database-placement-on-two-shards)
at `b7829ee16dc6ba20` passed five histories with 69 steps on each
applicable target. It checks ordered errors, cursor refreshes, counting
and mutation with direct observations of both stores. The original
Mako run failed the remote selection at step seven and the C admin
call. The implementation now routes by the catalog entry, keeps
the selected primary in placement history and fails a missing peer.
Ten focused Rust tests, Clippy, formatting, 921 offline tests and
re-extraction from 1,264 documents passed. The vendored BSON code
continues to report six lifetime warnings.

This is a bounded IPv4 loopback profile. Each remote operation opens
a connection, verifies the primary and the reciprocal configuration
and waits for the member's own result. A pool, cross-shard operations,
mixed DDL, distributed transactions and failover need separate work.

### Two-shard interruption and restart

The [two-store recovery case](interface.md#two-shard-recovery)
at `b6726a11effb66b0` passed two histories including its setup and
49 steps on durable Mako and separately on MongoDB 8.0. Each was
interrupted after two independent flushes. The router read the
original placements, a subsequent remote write succeeded and the
data was present only on the intended member. Memory has no recovery
verdict. All 923 offline tests passed, including removal of either
flush as a counterexample.

### Primary changes and draining barriers

The [owner changes](interface.md#empty-database-moves-and-draining)
at `302158bf48e8dd43` had eight histories and 110 steps on each
target. Both Mako runs passed every step with the source-review
verdict. On MongoDB 8.0.38 seven histories and 105 steps passed.
`owners_drain_paused` failed step six with four subsequent steps
skipped. The second removal completed after independent off-state
checks before each call. The [explicit balancer condition](https://www.mongodb.com/docs/v8.0/reference/command/removeShard/)
is mandatory under `owners.wait_balancer`. Do not use that result to
change the requirement.

Eleven filtered Rust tests and 925 offline tests passed. Formatting
and Clippy passed with the existing vendored warnings. This slice
has no live collection transfers. It checks primary changes with no
user collections, a remaining database, paused balancing, admission
during drain and empty-shard retirement.

### Full checkpoint through two-store recovery

Frozen commit `5232d3c9d`, tree `9e1cd5c8966b`, contract
`b6726a11effb66b0`. The source inventory reproduced 1,264 documents
and the pinned C driver. Its header check validated 769 public
declarations with 767 available symbols. The generator had 1,601
histories, 12,163 steps, 1,755 mandatory rules and 193 explicitly
modeled C entry points. All 923 offline checks passed. Scheduled
counts below include independent setup histories.

| Target | Histories passed | Steps passed | Seconds including deployment | Verdict |
| --- | --- | --- | --- | --- |
| Mako memory | 1,677 / 1,677 | 12,179 / 12,179 | 311.339 | Source review |
| Mako durable | 1,733 / 1,733 | 12,847 / 12,847 | 327.415 | Source review |
| MongoDB 8.0.38 | 1,616 / 1,733 | 12,526 / 12,847 | 504.796 | Failed |

Memory excluded 45 histories and carried 61 mandatory review IDs
and 19 separate source questions. Both persistent runs carried 62
mandatory review IDs and 20 separate questions. All 117 failing
MongoDB steps involve 59 of the mandatory review IDs. Another 204
steps were skipped after failures. There were no blocked histories.
This snapshot predates the empty-primary change, draining profile
and disabled-balancer review. The synthetic driver peer has its own
results and contributes no deployment credit.

### Full checkpoints through mixed-owner writes

On `87a8cceb0`, tree `b75d48df807e` and contract
`d4aa43f593a588e0`, 941 offline checks passed. The generator
covered 1,613 histories, 12,506 steps and 1,785 mandatory rules.
The memory run completed 1,697 histories and 12,609 steps in
312.442 seconds with source review pending. Durable storage
passed 1,756 of 1,757 histories and 13,382 of 13,406 steps in
324.690 seconds. Concurrent inspection could prevent a move from
starting. The failure at step 13 of `move_complete` skipped 23
later steps. The independent MongoDB 8.0.38 run completed 1,639 of
1,757 histories and 13,080 of 13,406 steps in 671.905 seconds.

The next checkpoint includes mixed-owner batches and the bounded
admission fix with its regression checks. Commit `0f6b50e07`,
tree `7844bd825a6d`, contract `3dd4ebd72148c51b`, 945 offline
checks passed. It predates the explicit `moveRange` examples.

| Target | Histories passed | Steps passed | Seconds including deployment | Verdict |
| --- | --- | --- | --- | --- |
| Mako memory | 1,707 / 1,707 | 12,810 / 12,810 | 314.153 | Source review |
| Mako durable | 1,767 / 1,767 | 13,607 / 13,607 | 329.067 | Source review |
| MongoDB 8.0.38 | 1,649 / 1,767 | 13,281 / 13,607 | 671.985 | Failed |

The latter counts include 136 extra setup histories on memory and
149 each on persistent storage. For both checkpoints memory excluded
47 histories and carried 62 mandatory review IDs and 19 separate
questions. Both persistent runs carried 63 mandatory review IDs and
20 separate questions. Each independent MongoDB check had 118
failing steps involving 60 existing mandatory review IDs, 208 steps
skipped and no blocked histories. The pending reviews preclude a
release verdict even where every scheduled history passed.

### Reusable C findAndModify options

Contract `4e5f8c399ea191d7` at `d396ee7a5`. Source verification
reproduced 1,266 documents and the C driver. All 953 offline checks
passed. The C call inventory has 209 of 769 declarations with at
least one modeled invocation. Its 16 new entry points include the
accessor for accumulated extra fields from the public header.

The no-server suite passed seven histories and 492 calls, including
107 new calls. Separate `modify-options` runs passed both histories
and all 151 steps on each of Mako memory, Mako durable and MongoDB
8.0.38. The 44-step command schedule covers one handle across five
writes, a second handle for removal, monitoring, validation bypass,
restoration of validation and the final documents. The extra no-server
run grants no additional deployment witnesses.

### Compiled history manifest

Contract `7dce32e000b58c02` at `5a124ec62`. All 958 offline checks
passed. Separate processes with hash seeds 172 and 239 generated the
same 1,650 digests including 21 synthetic cases. The single-history
JSON for `driver-modify-command` reproduced the corresponding row.
Tests changed requests and predicates under the original name and
verified refusal before adapter or server startup.

Each `driver-settings` deployment run passed 12 histories and 725
steps on its own target. The synthetic `exact_multiple` case passed
both batches and six inputs. Reports now carry verified per-history
digests. The manifest represents bounded histories. It cannot
establish that a generator covers every documented value.

### Session and transaction setting checks

Contract `27fd83896ccbbe64` at `5eeade037` includes 1,633
deployment histories, 13,099 steps and 1,807 mandatory rules.
The C inventory records modeled calls for 237 of 769 declarations.
All 963 offline checks passed. Nine local histories passed 590
calls with no server. The 98 new calls cover original, cloned
and nested options, wide limits, optional flags and timestamps.

The `session-options` suite passed five histories and 169 steps
independently on each of memory, durable storage and MongoDB 8.0.38.
Four replica setup steps are included. The checks cover configured
snapshot time, invalid starts, the local session identifier, inherited
and overridden transaction concerns, two commits and one abort.
They leave network faults and pinning under routing for separate
histories.

### Application transaction callbacks

At `0122373b5`, contract `deb7ffe843eb3249`, 966 offline tests
passed. There are 1,267 pinned documents plus the C release.
The callback entry point brings the C call inventory to 238 of
769 declarations. Each `callbacks` run passed ten histories and 76
steps independently on Mako memory, Mako durable and MongoDB 8.0.38.
One history sets up the replica. Nine call programs cover manual
completion, returned errors, bounded application retries and checking
the resulting documents. They leave server-reported commit errors and
the actual retry time limit for other checks.

### Full checkpoint through callback and commit checks

Commit `8c06ba6ad`, tree `126dacc44c05`, contract
`bfa1398f10d16b81`. The source inventory reproduced 1,267 documents
and the C driver. There were 969 passing offline checks, 1,642
deployment histories with 13,171 steps, 1,811 mandatory deployment
rules and 238 C calls with partial witnesses. The per-history manifest
also covers 30 synthetic driver cases.

| Target | Histories passed | Steps passed | Seconds including deployment | Verdict |
| --- | --- | --- | --- | --- |
| Mako memory | 1,740 / 1,740 | 13,526 / 13,526 | 312.701 | Source review |
| Mako durable | 1,800 / 1,800 | 14,323 / 14,323 | 326.514 | Source review |
| MongoDB 8.0.38 | 1,682 / 1,800 | 13,997 / 14,323 | 671.857 | Failed |

Repeated setups contribute 145 histories on memory and 158 in each
persistent run. Memory excluded 47 histories and carried 62 mandatory
reviews plus 19 separate questions. Both persistent runs carried 63
mandatory reviews and 20 separate questions. The independent MongoDB
run had 118 failing steps involving 60 existing mandatory review IDs,
208 skipped steps and no blocked histories. This checkpoint predates
the routed growth and targeted atomic checks.

The local C suite completed 590 calls in nine histories. All nine
commit peer programs passed. They checked 12 transaction attempts,
18 commits and nine endSessions commands. The insert peer passed
nine of 12 cases and exhaust passed eight of nine. The mandatory
ordered-stop and initial-flag questions remain open. These peer
results cannot certify a storage target.

### Unified driver program index

Contract `0839323ab321f3d0` in `58c0a65ae` pins the Unified Test
Format and schema 1.30. All 997 offline checks passed and all 1,269
documents verified. The [case index](README.md#published-driver-cases)
contains 1,629 cases across 435 suites, with 3,890 operation nodes.
At this checkpoint 910 cases qualified for an ordinary 8.0 deployment
under their declared gates, 523 were conditional, 188 were outside the
version and eight were marked to skip. Audits checked selected
assertions for 154 candidates. Two generations reproduced all 1,699
history digests without changes. This inventory adds no live verdict.

### Full checkpoint through estimated counts

Frozen tree `9789afe57cfd` ran contract `60240393230ba177` with
the session refresh probe. The compiler covered 1,694 deployment
histories, 14,678 steps, 1,846 mandatory rules and 343 of 769
public C functions. The model peer had 32 additional histories.
The 1,008 offline tests passed. Separate deployments repeat setup
steps. Report counts include those repetitions.

- Memory completed 1,802 of 1,802 histories and 15,135 of 15,135
  steps in 315.013 seconds with 156 additional setups. It excluded
  48 inapplicable histories. The source-review verdict includes
  62 mandatory questions and 19 separate review rules.
- Durable completed 1,865 of 1,865 histories and 16,034 of 16,034
  steps in 329.229 seconds with 171 additional setups. It has 63
  mandatory questions and 20 separate review rules.
- MongoDB 8.0.38 completed 1,747 of 1,865 histories and 15,708 of
  16,034 steps in 671.684 seconds. Its 118 failing steps involve
  60 previously registered mandatory reviews. Another 208 steps
  were skipped after failures. No deployment was blocked.
- All 714 local C calls passed across sixteen cases. The commit
  peer passed nine of nine cases and the estimate peer passed
  both cases. The insert peer passed nine of twelve. The exhaust
  peer passed eight of nine. Keep `client.split_stop` and
  `client.exhaust_flag` open.

The later literal key and published update programs have their own
snapshots. No diagnostic is used as another target's expectation.

### Published CRUD and full suite audit

Frozen tree `ab037586aef9` used contract `3229a5e2c316622d`
and harness `1071cab4ae6c898`. The registry contained 1,903
deployment histories with 15,642 steps and 1,862 rules. Each run
included 1,039 offline tests. Additional replica bootstraps account
for the difference between compiled and applicable counts.

- Memory passed 2,013 histories and 16,115 steps in 318.195 s.
  It excluded 48 histories and included 158 additional bootstraps.
  There were 63 mandatory reviews and 19 other source questions.
- Durable passed 2,076 histories and 17,014 steps in 334.185 s.
  It included 173 additional bootstraps. There were 64 mandatory
  reviews and 20 other source questions.
- MongoDB 8.0.38 passed 1,958 of 2,076 histories and 16,688 of
  17,014 steps in 671.619 s. Its 118 failing steps implicate
  60 registered mandatory questions. Another 208 steps were
  skipped after a failure. No deployment was blocked.
- All 714 local C calls passed across 16 cases. Of 65 private peer
  cases, the commit (9), estimate (2), unacknowledged hint (26),
  individual write error (4) and bulk error (3) suites passed.
  Exhaust passed eight of nine. Insert batching passed nine of
  twelve. Retain `client.exhaust_flag` and `client.split_stop`.

Each result is scoped to this revision. The later versioned programs
have their own focused checkpoint. Outstanding reviews block release.

### Full checkpoint through GridFS identifiers

At `ac84d51f5`, tree `2c61916403c6`, contract `f52f1d63fe9eae54`,
the manifest held 1,963 deployment histories and 93 private peers.
Source verification and 1,080 offline tests passed. All deployment
reports used harness `a5e85ee2e74cee4`. Additional replica setup is
counted in each applicable report.

- Memory passed 2,075 histories and 16,503 steps in 320.145 s. It
  excluded 38 recovery and ten multi-voter histories and included 160 additional
  bootstraps. Its verdict requires source review of 63 mandatory
  rules and 19 other questions.
- Durable passed 2,138 histories and 17,402 steps in 336.146 s,
  including 175 additional bootstraps. Its verdict requires source
  review of 64 mandatory rules and 20 other questions.
- MongoDB 8.0.38 passed 2,019 of 2,138 histories and 17,074 of
  17,402 steps in 671.933 s. Each of 119 failures involves a
  registered mandatory review. Together they touch 60 such rules.
  Another 209 steps were skipped after failures. No deployment was
  blocked.
- The real C driver passed 714 local calls across 16 programs and
  86 of 93 private peer cases. Ordered inserts have three failures,
  exhaust has one, and metadata has three. All five underlying
  obligations remain mandatory.

This checkpoint precedes the 18 published causal programs. Keep
its independent reports tied to their original history digests.
Source questions and missing coverage still block release.

### Published assertion baseline

At `0683fe062`, the pinned test definitions yield 8,705 assertion
sites in 1,629 cases. Six suite groups have a first review at this
level. Of the sites, 287 have a modeled witness, six have a narrower
check and 4,566 are open. Another 3,844 are gated and two explicitly
ignore the operation result and error. The index preserves 76
empty event groups that require silence.

The source audit verified 1,271 documents and libmongoc 2.6.1.
All 1,089 offline checks passed. The two seeded exports reproduced
the 2,074 existing history digests. This review adds no target verdicts.

### First review of every linked case

At `37c64412b`, each of 41 Stable API examples and ten image
scenarios has per-operation and per-event evidence. The CRUD review
covers another 238 cases. Across the nine reviewed groups the ledger
has 1,308 modeled sites, 24 partial sites and 3,527 open sites.
The other 3,846 are gated or explicitly ignored. All 352 named
histories in this part of the inventory have individual assertion
dispositions. A narrower check still needs work.

In particular, scripted peer faults leave server failpoint installation
unverified. The count view uses a private namespace in place of an
initial drop. Two sorted collection bulks infer a reply count, and
one empty-filter update admits a second consistent choice.
The C runner's five counters and upsert ID map are checked from the
actual reply predicates. Its normalized result omits inserted IDs.

Snapshot `1afc7a163a6e9804` passed the pinned source audit and 1,095
offline tests. Two seeds reproduced the 2,074-entry manifest.
The added C result clause changes 33 history digests. Target verdicts
remain separate.

### Published snapshot reads

The [snapshot programs](interface.md#published-snapshot-reads) at
`0926ae9d9` use two session handles on one libmongoc client. They
bind the first timestamp at its reply path, check the getter,
and carry both components through saved-time session creation.
The source audit accounts for all 125 assertion sites. Eight
multi-value results have membership checks with order left open.

The pinned source check and 1,100 offline tests passed for
`e1b1306f866f5301`. The 2,087 history hashes reproduced with two seeds.
Restoring the two extended session rule scopes and omitting these
13 histories reproduces the prior manifest. On tree `6e21efb9da44`,
each of the following independent runs included a replica bootstrap
and 13 new histories.

- MongoDB 8.0.38 passed 14 histories and 197 steps in 1.914 s.
- Memory passed 14 histories and 197 steps in 0.467 s.
- Durable passed 14 histories and 197 steps in 0.407 s.

The driver has no distinct convenience helper. The programs use
the public read command path in the C runner's operation code.
The [upstream runner](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/tests/unified/runner.c#L61-L63)
skips two distinct-related examples. These reports concern our
contract only.

### Full checkpoint through CRUD assertion review

The frozen tree `bf812ce018ae` at `3a61a7385` used contract
`1afc7a163a6e9804` and harness `eb009f9ff75bdb1`. Each target was
checked independently. None was blocked.

- Memory passed 2,093 histories and 16,758 steps in 323.298 s.
  There were 160 additional replica bootstraps. Recovery and voter
  cases account for 48 exclusions. There are 63 mandatory reviews
  and 19 other source questions.
- Durable passed 2,156 histories and 17,657 steps in 336.342 s with
  175 additional replica bootstraps. There are 64 mandatory reviews
  and 20 other source questions.
- MongoDB 8.0.38 passed 2,038 of 2,156 histories and 17,331 of
  17,657 steps in 671.789 s with 175 additional replica bootstraps.
  The 118 failed steps touch 60 registered mandatory reviews.
  There were 208 skipped steps after failures. Every failed step
  has a mandatory source review.
- The C driver passed all 16 local programs and 86 of 93 private
  peer cases. Ordered inserts have three failures, exhaust one and
  metadata three. All five driver obligations remain mandatory.

This checkpoint predates the 13 published snapshot programs.

### Upstream runner exclusions

At `8bc6a932e9f566fa` the pinned [runner table](inventory/runner_skips.jsonl)
has 69 selectors, including two duplicate rows and three unmatched
entries. It excludes 98 distinct published cases, 81 ordinary
candidates, 15 conditional and two for other versions. Five have
contract histories. Source verification and 1,102 offline tests
passed. All 2,087 history digests remained unchanged.

### Snapshot rejections

At `aef7a62bf` the [server error programs](interface.md#snapshot-rejections)
cover all 12 published rejections. The contract checks that a
session-bound command reaches the server, that its failed callback
and API error agree on the code, and that a read outside the session
returns the seed data. All 48 source assertions have model checks.

The source audit and 1,106 offline tests passed. Two seeds produced
the same 2,099-entry manifest for snapshot `5b2dba081a91f087`.
Restoring the three expanded rule scopes and removing the 12
programs reproduced every prior digest.

The independent checks on tree `6a28ea487c3e` each included one
replica bootstrap, three standalone examples and nine single-voter
examples.

- MongoDB 8.0.38 passed 13 histories and 160 steps in 2.881 s.
- Memory passed 13 histories and 160 steps in 0.370 s.
- Durable passed 13 histories and 160 steps in 0.323 s.

These cases do not establish a universal error code for every invalid
combination of command and read concern.

### Implicit sessions on retried reads

[Five private peer cases](interface.md#implicit-retry-sessions)
cover the remaining three ordinary session examples and two
retryable find examples. At `c29973409` three cases passed and
two exposed an adapter input type error before sending the query.
The C adapter takes a level string for the collection setting.
At `1f932b265` only the two affected history digests changed.
Both retained the exact command predicates.

Source verification and 1,109 offline tests passed, and the two
exports reproduced 2,104 hashes for `111cfd1030800545`.
All five peer histories passed with two find attempts and one
endSessions command each. The three shutdown scripts used two
connections each. Codes 134 and 262 used one connection each.
Each failpoint setup remains partial. All 28 ordinary session
cases have a link, including the three private scripts. Three
older-version exclusions remain visible.

### Published commit sequences

The [commit programs](interface.md#published-commit-sequences) at
`1cb5cecaa` account for 87 assertion sites, including 22 command
events, six errors and nine collection outcomes. They check
transaction state after every source operation. The impossible
acknowledgement case also checks committed data after a failed
C call.

Contract `6108c1930a222933` passed source verification and 1,114
offline tests. The 2,114-entry manifest reproduced from two seeds
with exactly ten additions. Tree `953712f4f5a1` gave these independent
results, including one replica bootstrap per run.

- MongoDB 8.0.38 passed 11 histories and 206 steps in 1.951 s.
- Memory passed 11 histories and 206 steps in 0.250 s.
- Durable passed 11 histories and 206 steps in 0.270 s.

**Transaction writes.** Contract `2fba21854` models 32 assertion sites
across three client bulk programs and the first retryable write program.
Each run includes replica setup. Offline validation passed 1,119 tests.
The memory run passed 5/5 histories and 82/82 steps in 0.277 s. Durable
passed 5/5 and 82/82 in 0.235 s. The MongoDB 8.0.38 validation run passed
5/5 and 82/82 in 1.948 s. Interrupted transactions require separate
transport obligations.

**Connection loss in a transaction.** Contract `8095335d3` passed
1,123 offline tests. The schedules cover 11 published assertions and
two partial setup sites. A private connection close covers the client
fault only. Memory passed 3/3 histories and 38/38 steps in 1.175 s.
Durable passed 3/3 and 38/38 in 1.123 s. MongoDB 8.0.38 validation
passed 3/3 and 38/38 in 2.109 s. All include replica setup, dirty-session
checks, abort and the subsequent read on a different session.

**GridFS read retries and file revisions.** Contract `41f600e34`
passed 1,128 offline tests. The 34 published cases have 139 modeled
and 53 partial assertion sites. These include 32 fault installations,
four disabled-client setups and 17 outcomes from a composition of file
methods. The optional by-name helper is absent from libmongoc.
Four additional programs select revisions with distinct dates.
Including replica setup, the memory run passed 39/39 histories and
357/357 steps in 13.557 s. Durable passed 39/39 and 357/357 in 13.610 s.
MongoDB 8.0.38 validation passed 39/39 and 357/357 in 16.527 s.

**Acknowledgement failures on applied writes.** Snapshot
`6a41bcf5331508bd` from `25899c3ce` passed 1,133 offline tests.
Fourteen published operations check the C error surface, original
command success and a subsequent read. The fourteen server failpoint
setups remain partial. The memory run passed 14/14 histories and 44/44
steps in 0.599 s. Durable passed 14/14 and 44/44 in 0.473 s. The MongoDB
8.0.38 validation run passed 14/14 and 44/44 in 1.312 s.

### Full checkpoint through GridFS retries

Tree `2f1395b8be4f` at `a5024770c` froze specification
`c65665a16cef31de` and adapter `ab48675287e190c`. The offline gate
passed 1,128 tests. This checkpoint predates the acknowledgement
error programs.

- Memory passed 2,172 applicable histories and 17,774 steps in
  336.630 s. The profile omits 38 recovery and ten voter histories.
  It performed 160 additional bootstraps. The source review verdict
  includes 63 mandatory rules and 19 other open questions.
- Durable passed 2,235 histories and 18,673 steps in 350.418 s,
  with 175 additional bootstraps. The source review verdict includes
  64 mandatory rules and 20 other open questions.
- The MongoDB 8.0.38 check passed 2,116 of 2,235 histories and
  18,342 of 18,673 steps in 671.482 s. Of 119 failing steps, 118
  involve 60 existing mandatory reviews. Another 212 steps were
  skipped. There were no blocked deployments. An immediate restart
  with changed options in `indexes_maintenance_recover` failed the
  required success predicate at step 14 with error 314. The
  [blocking rule](https://www.mongodb.com/docs/v8.0/reference/command/autoCompact/#blocking)
  allows a restart once disabled. The timing of that transition
  after a successful stop needs review.
- The C driver passed 16 local programs and 91 of 98 private peer
  cases. The seven failures involve three ordered insert cases, one
  exhaust request and three metadata cases. All five cited rules
  remain mandatory.

### Catalog acknowledgement errors

The relay in `70b4f4ac8` selected the first matching setup command
in the create case. Adapter `a87fc5db5` counts preceding matching
events from the plan. The predicates and inputs are unchanged. For
snapshot `b7907f6563921364` the offline gate passed 1,138 tests.
Memory passed 21/21 histories and 75/75 steps in 0.757 s. Durable
passed 21/21 and 75/75 in 0.711 s. The independent MongoDB 8.0.38
validation passed 21/21 and 75/75 in 1.668 s. The seven added cases
cover ten modeled and eight partial assertions. The wildcard call
uses a single-index method because the optional helper is absent.

### Immediate compaction restart

Snapshot `92e7c08ec0f9b372` at `f4459e69b` distinguishes a
reconfiguration immediately following a stop from a fresh enable or
a process restart. The success requirement is unchanged. All 1,139
offline tests passed. Memory passed 11/11 histories and 129/129 steps
in 1.732 s. Durable passed 12/12 and 147/147 in 1.088 s. MongoDB 8.0.38
validation passed 11/12 and 145/147 in 10.773 s. The immediate restart
succeeded in this run. Repeating an identical configuration failed
the rejection requirement and one follow-up was skipped. Both
`maint.same` and `maint.restart` remain mandatory for source review.

### Complete first mapping for write concern errors

At `16cb2d3b5`, specification `f916446873aec3d8` checks 28
published client programs and a raw map-reduce command program.
The offline gate passed 1,143 tests. Memory passed 29/29 histories
and 137/137 steps in 1.050 s. Durable passed 29/29 and 137/137
in 1.021 s. MongoDB 8.0.38 validation passed 29/29 and 137/137
in 2.040 s. On upload failure the check distinguishes a chunk
acknowledgement from an acknowledgement for published file metadata.

Of 70 assertions in this family, 27 have complete source mappings.
The 28 failpoint installations and five optional helper assertions
are partial. Ten assertions from five encryption cases are gated.
Each later extension still needs source evidence and an independent
execution result.

**Writes with lost requests and replies.** Tree `2657b2796dae` froze
`6440adbde32713c3` after 1,149 offline tests. The `write-retries` suite
checks 32 published programs plus replica setup. MongoDB 8.0.38 passed
33 histories and 99 steps. Mako memory passed 33 histories and 99 steps.
Mako durable passed 33 histories and 99 steps. The checks include retry
identity and budget, three preimage methods, increment upsert, insert
ordering and retry exclusions. The harness controls the request or
acknowledgment at a private connection boundary. Internal commit interruption
and the failpoint configuration operation remain outside this claim.

**Retryable collection groups.** With 1,155 offline tests passing,
tree `f9467e8fb084` froze `685e7b43f008dd4b`. MongoDB 8.0.38 passed
48 histories and 360 steps of `write-retries`. Mako memory passed 48
histories and 360 steps. Mako durable passed 48 histories and 360 steps.
The 15 new programs cover grouped collection operations, response labels
and ordered prefix results. Internal statement timing and discrimination
between identical errors remain open.

**Client bulk retry coverage.** The remaining seven ordinary retryable
write inputs cover command and client exceptions, disabled retries,
multi-document groups and acknowledgment errors. All 54 ordinary
retryable-write inputs now have programs. Of their assertion sites, 173
are modeled and 47 have partial fault checks. The 20 conditional inputs
and three for other versions remain separate. Tree `4455c452d25d` froze
`bb8558b96bd1c6c7` with 1,160 passing offline tests. MongoDB 8.0.38 passed
55 histories and 381 steps. Mako memory passed 55 histories and 381 steps.
Mako durable passed 55 histories and 381 steps.

**Native BSON values and comparisons.** Tree `795be78b0de0` froze
`23d9f48ba5a312e9` after 1,166 offline checks. MongoDB 8.0.38 passed
the eight histories and 142 steps in `bson-values`. Mako durable passed
eight histories and 142 steps, including the journaled recovery history.
Mako memory passed seven histories and 97 steps, with recovery excluded.
The source table records all 21 native types and these histories use 18.
Undefined, DBPointer and Symbol remain open.

### Full checkpoint through retryable writes

Tree `ada0d72ec876` at `cc8e415d5` froze `bb8558b96bd1c6c7` and
adapter `34690a05cd083db` with 1,160 passing offline tests. This run
predates the native BSON histories and the fresh session-cache setup.

- Mako memory passed all 2,255 applicable histories and 18,288 steps
  in 497.023 seconds. It excluded 48 recovery or voter histories and
  performed 160 extra bootstraps. The verdict includes 64 mandatory
  reviews and 19 other open questions.
- Mako durable passed 2,317 of 2,318 histories and 19,179 of 19,187
  steps in 527.806 seconds. In `sessions-uid`, step 9 returned an empty
  local listing. Seven steps were skipped. There were 175 extra
  bootstraps, 65 mandatory reviews and 20 other open questions.
- MongoDB 8.0.38 passed 2,199 of 2,318 histories and 18,855 of 19,187
  steps in 774.481 seconds. There were 119 failed and 213 skipped
  steps. Of the failures, 118 involve 60 existing mandatory reviews.
  In `indexes_maintenance_recover`, step 13 returned error 314 on the
  disable immediately after enabling following a process restart.
  The earlier issue at step 14 concerned the following start.
  No deployment was blocked in any of the three runs.
- The pinned driver passed all 16 local cases and 91 of 98 peer
  cases. Seven failures remain across the five mandatory driver reviews.

### One driver preparation and a fresh session interval

With `driver-model --offline --suite all` at `abb38e9ef`, 114 programs
ran in 24.158 seconds including 15.836 seconds of common preparation.
All 13 reports are separate. All 16 local programs passed. Seven of
98 peer cases failed, retaining all five mandatory review rules.

The local session command enumerates the in-memory cache, which a
periodic refresh can drain between operations. A private election does
not establish a fresh cache interval. This is a possible cause of the
durable failure. The failed run did not record refresh timing.
At `7804796e0`, specification `24474517955235d5` establishes a new
interval with the session-store setup. It requires all three local
session rows and verifies the same owner and cursor effects. The
offline run passed 1,169 tests. The focused `sessions-uid` run passed
both histories and 24 steps on each of MongoDB 8.0.38, Mako memory
and Mako durable. A new full run is still required.

**Compaction transition review.** In `23f0cfa912f7d607`, separate
mandatory checks now cover the immediate stop and subsequent restart.
Neither permits an error or a retry. The offline gate passed 1,170
tests. In `maintenance`, Mako memory passed 11 histories and 129 steps,
excluding recovery. Mako durable passed 12 histories and 147 steps.
MongoDB 8.0.38 passed 11 of 12 histories and 145 of 147 steps.
The repeated enable in `indexes_maintenance_same_options` did not
satisfy the required rejection. Both immediate transitions succeeded
in the focused run. All three questions remain under mandatory review.

- `b9d3ba806` specifies all 21 BSON tag names and numeric codes for storage
  and type selection, including the deprecated types. On contract
  `9f9fb6d4f0d80ce1` the 1,172 offline checks passed. The focused
  `bson-values` run passed 10/10 histories and 127/127 steps in memory.
  Durable Mako passed 11/11 and 178/178 including restart. MongoDB 8.0.38
  passed 11/11 and 178/178 independently. This is bounded value and type
  coverage. Full BSON ordering, every binary subtype and arbitrary nested
  representation remain open.

### Published adaptive retries

`c9a1fd4b4` freezes 55 backpressure cases for direct commands, collection
reads, writes and output pipelines. Contract `b57234979a910364` passed
1,179 offline checks. In the focused `backpressure` run, memory passed
56/56 histories and 169/169 steps. Durable Mako independently passed 56/56
and 169/169. MongoDB 8.0.38 passed 56/56 and 169/169. Each count includes
the replica setup. These are client observations with bounded errors supplied
by the relay. The assertion ledger adds 361 modeled and 58 partial sites,
including the 55 simulated failpoints and three optional helper calls.

`cbc67d053` adds the two continuation cases. On `5c22d05d49784716`,
1,180 offline checks passed. The focused suite passed 58/58 histories
and 175/175 steps in memory, 58/58 and 175/175 on durable Mako, and
58/58 and 175/175 on MongoDB 8.0.38. The ledger verifies 383 assertions
in this family and keeps 60 partial.

### Full checkpoint through native BSON

Tree `a9ed739c68d5` at `a1ac1db9b` froze contract `9f9fb6d4f0d80ce1`
and adapter `eb7e94a6080aa00`. This run includes the session preparation
and immediate compaction review. The overload histories landed later.

- Memory passed all 2,265 applicable histories and 18,419 steps in
  370.969 seconds. There were 49 exclusions and 160 extra bootstraps.
  Its source-review verdict includes 65 mandatory reviews and 19 other
  open questions.
- Durable Mako passed all 2,329 histories and 19,369 steps in 389.983
  seconds. There were 175 extra bootstraps. Its source-review verdict
  includes 66 mandatory reviews and 20 other open questions.
- MongoDB 8.0.38 passed 2,210 of 2,329 histories and 19,041 of 19,369
  steps in 671.800 seconds. The 119 failures involve 60 mandatory
  reviews. The runner skipped 209 dependent steps. There were 175
  extra bootstraps, 66 mandatory reviews and 20 other open questions.
  No deployment was blocked in any of these runs.
- Private driver checks ran in 17.741 seconds including 10.707 seconds
  of shared preparation. All 16 local programs passed. Of 98 peer cases,
  91 passed. Seven failed across the five existing source reviews for
  command splitting, exhaust and metadata.

The catalog and database reads in `1486d1f85` bring the suite to
78 specified programs. Contract `de364122f8f56789` passed 1,181 offline
checks. With one setup, memory passed 79/79 histories and 238/238 steps.
Durable Mako passed 79/79 and 238/238. MongoDB 8.0.38 passed 79/79 and
238/238 independently. The three calls to the optional index-name helper
use a listing and remain partial.

`6faf78b39` freezes the three watch scopes and the observable part of
connection check-in. Contract `85c26240aaa5e7ad` passed 1,183 offline
checks. Memory passed 89/89 histories and 284/284 steps. Durable Mako
passed 89/89 and 284/284. MongoDB 8.0.38 passed 89/89 and 284/284.
The 88 mapped cases include 581 modeled, 94 partial and seven open
assertion sites. All seven open sites require pool monitoring.

`d7dce65d7` covers the six one-insert client and collection bulk cases.
On `40e393b0f27ee163` the offline suite passed 1,184 checks. The
`backpressure` suite passed 95/95 histories and 347/347 steps in
memory, 95/95 and 347/347 on durable Mako and 95/95 and 347/347 on
MongoDB 8.0.38. All include replica setup.

`6001b3b62` finishes the first mapping of all 103 ordinary backpressure
cases. On contract `0f2a4ebba7cc5d9b`, the 1,185 offline tests passed.
Including replica setup, memory passed 104/104 histories and 385/385
steps. Durable Mako passed 104/104 and 385/385. MongoDB 8.0.38 passed
104/104 and 385/385. All 799 assertion sites in these four files are
classified. The 680 modeled sites cover the verified results, events and
setup calls. The 112
partial checks cover 103 supplied faults and nine optional helper sites.
The group and six individual CMAP events remain open.

### Transaction overload

`2faf003ec` specifies nine transaction programs. Contract
`4ee94a7389608306` passed 1,189 offline checks. The focused run
passed 10/10 histories and 142/142 steps in memory, 10/10 and 142/142
on durable Mako and 10/10 and 142/142 on MongoDB 8.0.38. The ledger
adds 84 modeled and nine partial sites. This verifies first-statement
retry flags, commit concern and local state after rejection. No case
establishes server expiry of an abandoned transaction.

### Single-router transaction recovery

`d7785e0d4` freezes contract `392a6d2bfb3e7ca5` with 1,192 passing
offline tests. The initial Mako checks failed at the first successful
statement of each of six routed transactions. The mandatory document
was missing. `1c5d7e15f` implements `route.transaction_token` in the
shared statement path. In the local single-participant implementation
the token starts empty and identifies the config shard once there are
pending writes. Direct member responses are unchanged.

On the frozen suite with its router bootstrap, memory passed 7/7 histories
and 78/78 steps. Durable Mako passed 7/7 and 78/78. MongoDB 8.0.38 passed
7/7 and 78/78 in its independent run. Four targeted Rust tests, formatting
and the crate Clippy check passed. Shared pin state on a single router
gives no evidence of failover or multi-participant commit.

### Two router addresses

The [paired profile](interface.md#two-router-addresses) is frozen at
`4b36afde5` on contract `11a1efc244ea4aad`. Its MongoDB 8.0.38 check
passed 3/3 histories and 46/46 steps with two private router processes.
Mako change `9108319bb` adds two loopback listeners sharing one engine,
connection budget and shutdown. The memory run passed 3/3 and 46/46.
The durable run passed 3/3 and 46/46. Each run passed 1,194 offline
tests. Six targeted Rust tests and the crate lint check passed.

The C client can choose either address. The observed server ID must
remain stable through completion and the session accessor must agree.
These checks leave independent router loss, multiple transaction
participants and cross-process state transfer open.

### Public session ownership

The [four ordinary unpin programs](interface.md#published-pin-transitions)
in `90ead3248` connect 22 published assertion sites to a C session on
two routers. Contract `5cbe4af0efcbe644` passed 1,197 offline tests.
The memory verdict covers 5/5 histories and 53/53 steps. The durable
verdict covers 5/5 and 53/53. The independent MongoDB 8.0.38 verdict
covers 5/5 and 53/53. This includes the private deployment bootstrap,
abort and three paths after commit. Interrupted operations remain open.

### Interrupted router completion

Contract `8013280ea79cad5f` at `e3990275e` links all seven ordinary
[unpin programs](interface.md#interrupting-the-pinned-router) to 34
modeled assertions and three partial targeted faults. All 1,199
offline tests passed. The memory check passed 8/8 histories and
83/83 steps. The durable check passed 8/8 and 83/83. The MongoDB
8.0.38 check passed 8/8 and 83/83. The extra history verifies the
config member and both routers before the C client starts.

The relay supplies the declared command errors. The driver must expose
or suppress them according to the transaction operation, preserve
the failure in command monitoring and clear its selected server.
Failpoint administration, automatic server labeling and orphaned
transaction cleanup remain open.

### Faults in routed writes

Contract `caab1f48ab840e60` at `3855b8a5d` adds 32
[second-statement programs](interface.md#second-statement-error-and-reselection).
The source audit covers 199 modeled assertion sites, 32 partial targeting
operations and one partial insert error with a command-only code name.
The 1,202 offline tests passed. With the unpin programs and topology
setup the memory run passed 40/40 histories and 499/499 steps. The
durable run passed 40/40 and 499/499. The independent MongoDB 8.0.38
run passed 40/40 and 499/499.

After a transient error, the abort must present the last successful
token even if a different router is selected. A private relay supplies
the declared errors. The selected driver programs make no claim about
independent router failover or server-side assignment of labels.

### Interrupted cursors, counts and commands

Contract `108e1110a15cda4b` at `eaf54767b` adds 15 published
[statement errors](interface.md#second-statement-error-and-reselection)
on reads, count and a generic database insert. The C adapter retains
the public count reply for this profile. The offline run passed 1,203
tests. Memory passed 55/55 histories and 694/694 steps. Durable storage
passed 55/55 and 694/694. MongoDB 8.0.38 passed 55/55 and 694/694.
Twelve ordinary transaction programs still need bulk API checks.

### All ordinary transaction programs

Contract `848f8ab40ebfe8a7` at `ebaae11b7` maps all 91 ordinary pinned
transaction cases to a named witness. The family has 609 modeled and
74 partial assertion sites. The last 12 programs exercise collection
and client bulk APIs on two private routers. The [pinning profile](interface.md#published-pin-transitions)
has 66 programs plus the config and router setup. It passed 1,205 offline
tests. The memory run passed 67/67 histories and 877/877 steps. The
durable run passed 67/67 and 877/877. The independent MongoDB 8.0.38
run passed 67/67 and 877/877.

The coverage ledger counts 688 ordinary cases and four conditional
cases with witnesses. Outstanding transaction work includes genuine
server failpoints, label assignment, cross-process recovery and
multiple participating shards. A source mapping remains distinct
from a passing implementation check.

### Full checkpoint through router pinning

Tree `fe6560d388d7` at `ebaae11b7` froze contract `848f8ab40ebfe8a7`
and adapter `9a6100be5ce714c`. This checkpoint includes native BSON,
all ordinary backpressure and transaction programs and both private
router addresses. The later published watches have separate evidence.
The offline checks passed 1,205 tests. No deployment was blocked.

- Memory passed all 2,452 applicable histories and 19,921 steps in
  409.604 seconds. There were 49 exclusions and 160 extra bootstraps.
  The verdict remains under source review for 65 mandatory rules and
  19 other questions.
- Durable Mako passed all 2,516 histories and 20,871 steps in 426.696
  seconds. There were 175 extra bootstraps, 66 mandatory rules under
  review and 20 other questions. The review gate remains open.
- MongoDB 8.0.38 passed 2,397 of 2,516 histories and 20,543 of 20,871
  steps in 672.934 seconds. All 119 failures involve at least one of 60
  mandatory rules under review. The remaining 209 dependent steps
  could not run. The profile had 175 extra bootstraps, 66 mandatory
  rules under review and 20 other questions.
- The pinned C driver ran 114 programs in 17.713 seconds, including
  10.658 seconds of shared preparation. All 16 local programs passed.
  Of 98 private peer cases, 91 passed. The seven failures involve
  ordered batch termination, the exhaust bit and three metadata rules.
  Preserve those five source conflicts independently of the deployment
  results.

### Published watch fields

Contract `927e80789b1f1761` at `6624c36b6` adds ten
[published watches](interface.md#published-watch-programs) with 34
modeled assertions. It passed 1,208 offline checks. With one setup
memory passed 11/11 histories and 96/96 steps. Durable Mako passed
11/11 and 96/96. MongoDB 8.0.38 passed 11/11 and 96/96 independently.
This covers collection comments, projected insert events, document
timestamps and cursor cleanup.

### Watch rejection and exact nested fields

`19539715c` specifies two opening failures and one token failure during
iteration. The initial watch audit allowed extra nested fields. That
was insufficient for the published empty cursor. The corrected
[watch rules](interface.md#published-watch-programs) in `0ecd4a0aa`
require exact nested fields in the audited commands and results.

Contract `df23c10ab038dffa` passed 1,210 offline tests. The 13 published
programs cover 41 modeled sites. With one replica bootstrap, memory
passed 14/14 histories and 116/116 steps. Durable storage passed 14/14
and 116/116. MongoDB 8.0.38 independently passed 14/14 and 116/116.
These results supersede the earlier watch counts. Review other families
that use a partial-field implication helper before crediting them
with full nested document matching.

### Watch visibility across namespaces

Contract `da73eb74b8a0bfb9` at `809b58f45` adds seven
[two-client programs](interface.md#watch-scope-and-an-independent-writer).
The source audit for the 20 programs in this suite now maps 82 sites.
The 1,212 offline tests passed. Memory passed 21/21 histories and
206/206 steps. Durable Mako passed 21/21 and 206/206. MongoDB 8.0.38
passed 21/21 and 206/206. The setup is a separate history.

The C client checks a collection, a database and a cluster with a
second writer. These cover buffered events, namespace filters and
generated document identity on one member. They do not establish
delivery across an election or a change of shard placement.

### Change stream resumption decisions

Contract `d074c6a56e2f1175` at `f80c8f9a4` adds 20 partial programs for
published watch failures. The relay injects private pre-dispatch failures.
The contract checks whether the C driver resumes, which token it sends,
and which event the caller sees. The cursor-checkout case exercises the
documented label decision without reproducing the internal checkout.
Timing, failpoint internals and additional fault schedules remain open.

The 1,216 offline tests passed. Each independent watch run checked 41
histories with 426 steps. Memory Mako passed in 4.198 s, durable Mako in
3.938 s and MongoDB 8.0.38 in 5.824 s. These are focused checks.

### Consecutive losses and document change events

Contract `7bb86deaae9e0bc4` at `1584c690c` covers two successive
connection losses. Require the same session and most recent position
even when the first reopened batch is empty. The 1,218 offline checks
included all four combinations of empty and nonempty first batches.
Memory, durable and MongoDB 8.0.38 each passed 42 focused histories
with 445 steps in 4.602 s, 4.183 s and 6.359 s respectively.

Contract `5768a4f4ce00b2f8` at `677dc937e` adds six published C driver
cases for the expansion option, mixed string and array paths, a specific
truncation and the ordered insert, update, replace and delete sequence.
The 1,223 offline checks passed. Each independent watch run passed
48 histories with 506 steps. Memory took 4.398 s, durable took 4.404 s
and MongoDB 8.0.38 took 5.999 s. The checks constrain these particular
examples and the final stored documents. General delta selection and
concurrent writers remain open.

### Catalog events and invalidation

Contract `0d0c1dadd00e790d` at `3f39a06df` adds nine published catalog
programs with independent collection identity checks, native setup error
handling and terminal batch accounting. MongoDB 8.0.38 passed the
57-history, 635-step watch group in 6.557 s. The presence of the UUID on
an expanded rename event remains a documentary question. If supplied,
it must identify the original collection.

The first Mako trials failed the view and bare collMod cases. The storage
journal now retains a bare collMod. Expanded database watches translate
committed view creation without exposing the backing catalog UUID.
The 1,228 offline checks and 11 targeted Rust tests passed. On the
unchanged contract the memory watch group passed 57 histories and
635 steps in 4.903 s. Durable passed its 57 histories and 635 steps in
4.835 s. Implicit time series views, general view changes and sharded
notifications remain separate work.

### Routed change stream

The initial adapter run at `d8d214e9f` lacked a collection handle on
the generic database command. It gave no sharding verdict.
Contract `ae1597fb0942b3ce` at `f6c7b4694` corrects the invocation
and accounts for 47 previously unlinked assertion sites in the expansion
and typed path files. Of the 537 published change stream assertions,
362 now have source checks, 21 have partial checks and 154 are gated.
All 67 ordinary cases have a named history.

The 1,230 offline checks passed. The independent MongoDB 8.0.38 watch
group passed 59 histories with 654 steps in 7.015 s. The first Mako
runs lacked the shardCollection notification. The initial placement
now journals the notification with the metadata commit. On the same
contract memory passed 59 histories and 654 steps in 5.146 s. Durable
passed its 59 histories and 654 steps in 4.917 s. The new Rust test also
checks resuming after the event and suppression on an ordinary watch.
A wider Rust test exposed an existing failure of checkMetadataConsistency
on a damaged routing table, reproduced at the preceding commit.

### Full checkpoint through change streams and metadata diagnostics

Contract `3147d068a64c1a81` at `0f14f6ffc` pins 1,331 documents and
libmongoc 2.6.1. The offline model classifies 13 of 18 published
inconsistency types. Five still need models. The deployment case checks
a healthy catalog. The damaged catalogs are synthetic inputs to the
offline model and targeted Rust tests.

Router diagnostics and their own cursors stay local when the catalog
cannot route ordinary reads. Owner and session checks still apply.
Nested overlaps preserve the greatest upper bound seen so far. The 47
focused Rust tests passed, including the previously failing damaged
catalog case. The full runs used tree `9e6517669b01` and adapter
`520144406447d1fe`. The sole difference from `adbcf1396` is a test fixture
that creates the third chunk through a split. No profile was blocked.

- Memory passed 2,509 applicable histories and 20,563 steps in
  415.989 seconds. There were 49 exclusions, 160 extra bootstraps,
  65 mandatory rules under review and 19 other questions.
- Durable Mako passed 2,573 histories and 21,513 steps in 431.864
  seconds. There were 175 extra bootstraps, 66 mandatory rules under
  review and 20 other questions.
- MongoDB 8.0.38 passed 2,454 of 2,573 histories and 21,185 of
  21,513 steps in 671.781 seconds. All 119 failures involve at least
  one of 61 mandatory rules under review. The remaining 209 dependent
  steps could not run. There were 175 extra bootstraps, 66 mandatory
  rules under review and 20 other questions.
- The C driver ran 114 programs in 19.437 seconds, including 12.383
  seconds of shared preparation. All 16 local programs and 91 of 98
  private peer cases passed. Seven failures cover ordered batch
  termination, the exhaust flag and three metadata obligations.

Both Mako profiles retain the source review gate. The 745 ordinary
cases with a named history and four conditional cases include 67
ordinary change stream cases. The 8,705 assertion sites include
3,423 modeled, 377 partial, 1,059 open, 3,844 gated and two ignored.

### Duplicate monitoring sources

Contract `a5a7742fdfd7ab98` checks byte equality before linking 16
republished monitoring cases to existing histories. This adds 72
modeled assertions and one partial assertion for the installation
of a server fault. The read and peer programs retain their original
execution boundaries. All 1,236 offline checks passed.

### Public monitored collection writes

Contract `66ee41966b23c0fc` at `3b3f61b35` adds 13 acknowledged write
programs and 52 source assertions, including six writes rejected at
item level. The callback batch and public cursor must agree on the
selected document after an unsorted single update or delete. The
1,242 offline tests passed. Memory passed 13 histories and 130 steps
in 0.378 s. Durable passed 13 histories and 130 steps in 0.319 s.
MongoDB 8.0.38 passed 13 histories and 130 steps in 1.111 s.
There are now 774 ordinary cases with histories and four conditional
cases. Of 8,705 assertion sites, 3,547 are modeled, 378 partial,
934 open, 3,844 gated and two ignored.

### Public ping and monitored bulk writes

Contract `e4f3b9a53e3a83da` at `52096b75f` adds four histories and
20 source assertions. All 33 ordinary cases in the monitoring subdirectory
have a named history. Memory passed 4 histories and 45 steps in 0.168 s.
Durable passed 4 histories and 45 steps in 0.131 s. MongoDB 8.0.38
passed 4 histories and 45 steps in 1.015 s. All 1,248 offline tests
passed. The logging subdirectory has 25 ordinary cases still open.

### Structured logging on one C client

Contract `a3aa90709de362d1` at `866951eb4` pins the logging
specification in the 1,332-document inventory. The first five programs
account for 27 assertions. The adapter now reads six public getters for
each observed log record and preserves the original document strings.
All 1,253 offline checks passed. Memory passed 5 histories and 100 steps
in 0.152 s. Durable passed 5 histories and 100 steps in 0.145 s.
MongoDB 8.0.38 passed 5 histories and 100 steps in 1.027 s.
The source ledger contains 3,594 modeled, 378 partial, 887 open,
3,844 gated and two ignored assertions. There are 783 ordinary cases
with histories and four conditional cases.

### Private redaction and disclosure checks

Contract `7b72f656eb1b3759` at `4e5c72a5d` adds 14 private log
programs and preserves two version gates. All 1,258 offline tests
passed. The redaction peer passed 14 programs in 8.828 s including
8.362 s of preparation. The separate visibility peer passed 9 programs
in 8.493 s including 8.256 s of preparation. The redaction checks
cover five server errors, five closed connections and four greeting
programs. No deployment received an account or authentication command.
The 67 new source sites include five partial failpoint installations.
Of 8,705 sites, 3,656 are modeled, 383 partial, 820 open, 3,844 gated
and two ignored.

### Operation identifiers in bulk logs

Contract `aafc7552ae477734` at `d0aafa269` adds two public collection
bulks and ten published assertions. All 1,259 offline tests passed.
Memory passed 7 log histories and 145 steps in 0.262 s. Durable
passed 7 histories and 145 steps in 0.184 s. MongoDB 8.0.38 passed
7 histories and 145 steps in 1.006 s. The successful bulk required
one operation id across commands. The failed bulk correlated the
public rejection and failed command with the log.

### Discovery callbacks and command log silence

Contract `7ddef9bcf272007e` at `d30b5c4b5` adds the discovery and
monitoring specification to the 1,333-document inventory. Both startup
schedules require a successful heartbeat and the server description
change. Only the ping appears in the command log. The two pool waits
remain partial. All 1,263 offline tests passed. Memory passed 2
histories and 43 steps in 0.182 s. Durable passed 2 histories and
43 steps in 0.049 s. MongoDB 8.0.38 passed 2 histories and 43 steps
in 0.911 s.

### Full checkpoint through command logging and monitoring

Contract `7d725cd8ad936830` at `249f9081c` pins 1,333 documents and
libmongoc 2.6.1. All 1,264 offline tests passed. Deployment runs used
adapter `c3f4757210ff98f1` and tree `a21b6990cc13`. No profile was
blocked. Each result belongs to its own target.

- Memory passed 2,535 histories and 20,926 steps in 411.201 seconds.
  There were 49 exclusions, 160 extra bootstraps, 65 mandatory rules
  under review and 19 other questions.
- Durable Mako passed 2,599 histories and 21,876 steps in 432.179
  seconds. There were 175 extra bootstraps, 66 mandatory rules under
  review and 20 other questions.
- MongoDB 8.0.38 passed 2,480 of 2,599 histories and 21,548 of 21,876
  steps in 672.390 seconds. All 119 failures involve at least one of
  60 mandatory rules under review. Another 209 dependent steps could
  not run. There were 175 extra bootstraps, 66 mandatory rules under
  review and 20 other questions.
- The C driver passed all 16 local and 105 of 112 private peer programs
  in 19.421 seconds, including 12.058 seconds of preparation. The seven
  failures involve five mandatory reviews covering ordered batch
  termination, the exhaust flag and client metadata.

Both Mako profiles retain the source review gate. Of 1,629 published
cases, 803 ordinary and four conditional cases have a named history.
All 58 ordinary command logging and monitoring cases have histories.
The family has 256 modeled, 14 partial and 49 gated assertion sites.
Across the 8,705 sites, 3,679 are modeled, 391 partial, 789 open,
3,844 gated and two ignored.

### Pooled server selection

Contract `83b5f2b9df1ff75f` names five ordinary successful selections
and one unsatisfiable tagged read. The focused suite includes setup.
All 1,270 offline tests passed. The in-memory run passed five histories
and 43 steps in 1.691 seconds. The three-member cases require durable
storage. Durable Mako passed eight histories and 67 steps in 5.497
seconds. Independent MongoDB validation passed eight histories and
67 steps in 29.227 seconds. The unreachable-server cases and the
load-balanced topology remain outside these runs.

### Unreachable server selection

Contract `28216f1c6369b642` names all ten ordinary server selection
cases. Four driver-only programs passed in 16.635 seconds including
8.505 seconds of preparation. Each listener closed at least one
identified greeting. Three programs closed four and one closed five.
The schedule permits repeated retries. The tests require an Unknown
description, one wait, selection failure and no command event.
Of 64 assertion sites, 55 are modeled, four fault installations are
partial and five require a load-balanced deployment.

### Ordinary endpoints and the loadBalanced URI option

Contract `81cc59cb0ffd45ab` at `0b04b669b` requires the ordinary
endpoint to answer modern hello without a service identifier. In-memory
Mako first failed both raw probes with error 115. Its two C programs
for the enabled option could not observe the required invalid-load-balancer
error. The earlier client-only suite also exposed this problem on
durable Mako.

After the fix, both Mako profiles passed seven histories and 14 steps.
Memory took 0.308 seconds and durable Mako took 0.215 seconds. Both
Rust handshake tests passed. Clippy finished with six BSON dependency
warnings. Independent MongoDB validation passed seven histories and
14 steps in 3.572 seconds. All 1,277 offline tests passed.

The two ordinary published load balancing cases are now linked. They
cover endpoint discovery with and without the option. A live service
behind a load balancer remains outside the tested profiles.

### Topology lifecycle callbacks

Contract `2c5b26871e9da7d3` adds three ordinary SDAM lifecycle
histories. Each pool records the full topology callback sequence and
checks identity and continuity through close. The standalone uses
explicit discovery mode. A separate load-balanced lifecycle is gated.
All 1,280 offline tests passed. The focused runs include startup.
Memory passed three histories and 22 steps in 0.688 seconds. Durable
Mako passed five histories and 36 steps in 2.408 seconds. MongoDB
passed five histories and 36 steps in 27.778 seconds.

### C background heartbeat modes

Contract `3abe20e3a7b9784b` adds the four ordinary monitoring-mode
programs. The first draft omitted the operation identifier returned
by the pool's command observer. The corrected contract requires a
BSON int64 at that position. The offline suite passed 1,284 tests.
Each focused run passed all four histories and 27 steps. Memory took
2.157 seconds, durable Mako 2.104 seconds and MongoDB 2.928 seconds.
The quiet poll measures at least 500 milliseconds after the first
success. The two cases for server versions below 4.4 remain gated.

### Topology debug logs

Contract `fd35812d9ec296fa` requires three topology lifecycles and
three successful heartbeat sequences. The six ordinary cases contain
46 modeled sites and nine partial ones. The partial sites concern
identifier presence and their enclosing message groups. All 1,289
offline tests passed. Memory passed six histories and 46 steps in
1.186 seconds, including setup. Durable Mako passed nine histories
and 68 steps in 3.261 seconds. MongoDB passed nine histories and
68 steps in 27.538 seconds.

### Failed heartbeat logs

All three private heartbeat failure programs passed on contract
`272b13a2b44d2289`. The selection failure suite passed four more
programs after sharing the listener implementation. The private peers
closed one matching greeting for each single-seed profile and three
for the replica set. No live server was part of those conversations.
Each server fault installation and the required driver connection
identifier remain partial.

### Initial monitor errors and readback

Contract `9a120d41b7b9d4a3` adds four recovery histories. The pool
must recover from four greeting command errors, two closed greetings
or two delayed greetings. A healthy streaming case requires a two-second
observation interval. Each history ends with an independent readback.
All 1,294 offline tests passed. Each focused deployment passed four
histories and 37 steps. Memory took 8.800 seconds, durable Mako 8.764
seconds and MongoDB 9.600 seconds. The three server fault installations
and a zero pool-clear count are partial.

### Full checkpoint through monitor recovery

Contract `3a075fabea4e42b0` at `08eb41715` pins 1,334 documents and
libmongoc 2.6.1. All 1,296 offline tests passed. The deployment adapter
was `86dfdb694c3f80b8` on tree `bebde87f2d8f`. No profile was blocked.

- Memory passed 2,563 histories and 21,117 steps in 442.671 seconds.
  It excluded 54 histories and made 160 extra bootstraps. The verdict
  remains under review for 65 mandatory rules and 19 other questions.
- Durable Mako passed 2,632 histories and 22,103 steps in 462.780 seconds.
  It made 175 extra bootstraps. The verdict remains under review for
  66 mandatory rules and 20 other questions.
- MongoDB 8.0 passed 2,514 of 2,632 histories and 21,777 of 22,103
  steps in 671.666 seconds. It made 175 extra bootstraps. All 118
  failures involve at least one of 60 mandatory rules and prevented
  208 dependent steps from running. Keep all 66 mandatory reviews and
  20 other questions open. A passing lock snapshot does not settle the
  earlier question about omitted conversion fields in `locks.report`.
- The C driver passed all 16 local and 112 of 119 private peer
  programs in 27.727 seconds, including 12.248 seconds of preparation.
  The seven failures involve the five mandatory reviews for ordered
  batch termination, exhaust and metadata.

The eight initial and established monitor programs passed all 83
steps in each independent focused run. On this contract, 839 of 910
ordinary cases and four conditional cases have a named witness.
Of 8,705 published assertions, 3,906 have full source mappings,
426 have partial checks, 527 remain open, 3,844 are gated and two
explicitly ignore both result and error. An ordinary endpoint with
no service identifier cannot demonstrate live load balancing.

### Application disconnects, timeouts and checkout

The four established application cases on `e1363860338afa27`
passed alongside the earlier monitors in 12 histories and 128
steps on each of memory, durable Mako and MongoDB. Dropping a batch
before dispatch preserved just the seed and the later acknowledged
batch. A timed-out find kept the server known while the affected
connection closed. CMAP waits and check-in order remain open.

The initial checkout fixture on `5486d2650a893bfe` misclassified
a second monitoring connection as an application socket. The pinned
[C background monitor](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/src/mongoc/mongoc-topology-background-monitoring.c#L100-L111)
starts a separate RTT monitor when a topology version is present.
Contract `dcaa0ef712235368` at `a9c6a878f` gates the insert on
that monitor's first poll. It retains both mandatory error labels,
the ban on sending an insert, no change to Unknown and unchanged
stored documents. A fourth connection fails the schedule.

With 1,335 pinned documents and libmongoc 2.6.1, all 1,301 offline
tests passed. The focused suite included 16 recovery programs and a
replica bootstrap. Memory passed all 17 histories and 168 steps in
27.275 seconds. Durable Mako passed in 27.091 seconds and the
independent MongoDB check passed in 29.133 seconds. This covers
single-node discovery, application failure and checkout. It leaves
the four empty CMAP streams, server fault installation and
multi-member recovery open.

### Concurrent shutdown, cancellation and primary changes

- On `8b74c9e082be7463`, two workers borrow distinct clients from
  one pool. A barrier requires overlapping requests before both
  delayed code 91 responses. The two shutdown cases and the earlier
  monitors passed 19 histories and 194 steps on each deployment.
  Memory took 30.466 seconds, durable Mako 30.310 seconds and the
  MongoDB source check 31.756 seconds.
- On `b5a1d81a8e50073d`, the active monitor closed before the
  numbered write retry. The retry kept its identity and independent
  readback found three keys. Both histories including bootstrap
  passed all 17 steps on each deployment.
- The first election checker on `70f256ced806dfb5` incorrectly
  compared pool identifiers with unrelated replica configuration
  member numbers. A typed inequality on `370ed1b0bdd24fe7` at
  `a489be17f` now compares the primary identifiers of one pool.
  Regression tests cover overlapping numeric namespaces, the same
  primary, an incorrect BSON type and selection of the old primary.
  All 1,309 offline tests passed. Two fresh three-voter deployments
  per target exercised a separate administrator and a 15 second
  limit for primary rediscovery. Durable Mako passed four histories
  and 44 steps in 5.272 seconds. Independent MongoDB validation
  passed four histories and 44 steps in 28.053 seconds. The memory
  profile excludes elections. Keep `client.primary_equal` under
  mandatory review because the published C driver program and the
  manual specify different timing preconditions.

These programs observe public callbacks, transport and stored
effects. CMAP event counts and server failpoint installation remain
separate obligations.

### Queued pool borrowers

Contract `9bef581ec70d93b1` at `0c8fd95d3` passed 1,312 offline
tests. The private pool with one client served six workers after
a pre-dispatch connection loss. The model requires one repeated
statement, five additional acknowledged worker results, a final
insert and exactly eight stored keys. The initial checker treated
a transaction number as a socket identifier. The typed comparison
now checks the replacement against the original socket. It still
rejects reuse of that socket or extra attempts.

All 21 histories and 219 steps in the monitor recovery suite passed
in 33.560 seconds on memory, 33.515 seconds on durable Mako and
34.727 seconds in independent MongoDB validation. Of 43 ordinary
discovery cases, 37 have a named witness. Six remain open for
minimum pool population and interruption of borrowed sockets.
The [pinned C runner exclusions](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/tests/unified/runner.c#L65-L95)
and missing public pool events prevent an unqualified CMAP claim.
The ledger still has 51 partial and 100 open discovery assertions.

### Unified runner examples

On contract `5184b590c171cd22` (tree `ea06835749e5`), the pinned source
audit and 1,320 offline tests passed. The 12 histories in
`--suite runner-programs` passed all 55 steps in each independent run
with libmongoc 2.6.1 on memory Mako, durable Mako and MongoDB 8.0.
The source maps 41 assertions in this family. It excludes one ignored
outcome and leaves unavailable pool events open. The cursor case
checks the fixture database at allocation, the buffered first row,
a bound getMore and destruction of a live cursor. Command failure
and stored command events have separate observations. Forty ordinary
runner examples still need a witness.

### GridFS generated uploads and partial reads

On contract `db697e11b4ba9791` (tree `dcb050aac3e0`), 1,329 offline
tests passed. The [five runner bucket examples](interface.md#generated-gridfs-identifiers)
account for ten mapped assertions. Independent `--suite gridfs`
runs passed 58 histories and 744 steps on memory Mako, 59 histories
and 780 steps on durable Mako, and 59 histories and 780 steps on
MongoDB 8.0. The reopen case needs persistent storage. The upload
and download histories use libmongoc 2.6.1 with a fresh bucket
prefix for each case.

### Full checkpoint through runner retries

Contract `19c73551bfd0b91f` at `17017a465` pins 1,335 documents and
libmongoc 2.6.1. All 1,325 offline tests passed. The deployment
adapter was `bca08be6717ee1b4` on tree `88d3aa8fc136`. No profile
was blocked. The 2,610 source histories include shared deployment
setup. An execution can need additional bootstraps.

- Memory Mako passed 2,595 histories and 21,323 steps in 460.871 seconds.
  It excluded 56 histories and made 160 extra bootstraps. The verdict
  remains under review for 65 mandatory rules and 19 other questions.
- Durable Mako passed 2,668 histories and 22,353 steps in 480.583 seconds.
  It made 177 extra bootstraps. The verdict remains under review for
  67 mandatory rules and 20 other questions.
- MongoDB 8.0 passed 2,550 of 2,668 histories and 22,027 of 22,353
  steps in 672.130 seconds. It made 177 extra bootstraps. Each of the
  118 failures involves at least one of 60 mandatory rules. Another
  208 steps depended on those failures. Keep all 67 mandatory reviews
  and 20 other questions open.
- Libmongoc passed 16 local programs and 112 of 119 private peer
  programs in 28.110 seconds, including 12.614 seconds of preparation.
  Keep the seven failures on metadata, exhaust and ordered batch
  interruption under five separate mandatory reviews.

The runner retries include client option selection, one retry with
no operation timeout, the two affected statements of a sharded
transaction and readback of stored effects. The source audit credits
fault placement at a relay only partially. Direct server failpoint
installation and connection pool callbacks remain separate questions.

### Transaction callbacks and session disposal

On contract `5e259fe0a454da25` (tree `46a0d2ee9452`), 1,331 offline
tests passed. Each independent `--suite callbacks` run passed 14
histories and 121 steps. The four additional histories verify the
effective options, the nested insert result and final state for
each of the [published settings sources](interface.md#application-transaction-callbacks).

On `14aa249026cf2a3a` (tree `d1dc3ef63576`), all 1,334 offline tests
passed. The 21 histories and 96 steps in `--suite runner-programs`
passed on memory Mako, durable Mako and MongoDB 8.0. This includes
the five retryable read examples and three
[session examples](interface.md#reuse-and-discard-of-server-sessions).
They check the operating client's command starts and keep the
server-side fault API outside this result.

### Transactional catalog visibility

Contract `5fcae7a0b50751de` (tree `84cb293a732c`) passed 1,337 offline
tests. Independent runs of `--suite transaction-catalog` passed six
histories and 57 steps on memory Mako, durable Mako and MongoDB 8.0.
They include replica initialization, a locally rejected update,
two committed catalog changes and their abort controls. A second
C client checked visibility inside and after each transaction.
The profile covers one writable participant with default local
read concern.

### Three-namespace runner watches

On contract `0e5d36ca5e412cfe` (tree `3f0c9ed5d8e9`), all 1,340
offline tests passed. The independent `--suite watch-programs` runs
passed 61 histories and 695 steps on each target. These include
cluster delivery across two databases and two consecutive resume
boundaries with single-document batches. The three source collections
are created before opening each stream. Faults were placed at
the relay.

### Runner CRUD results

Contract `479c18887e88c91f` (tree `bfcccff99f90`) passed 1,344
offline tests. Each independent `--suite runner-crud` run passed
seven histories and 51 steps. These include [five runner examples](interface.md#runner-crud-results)
and two replica bootstraps. The unordered duplicate case permits
either duplicate input to incur the error, requires the third insert
to survive and checks the collection after the write.

### Application greeting visibility

On contract `6947e9b46cabe1b6` (tree `30f1d74add83`), 1,348
offline checks passed. Each independent `--suite runner-programs`
run passed 25 histories and 186 steps. The [greeting programs](interface.md#application-greeting-visibility)
observe started and succeeded callbacks for 18 application calls
across 12 isolated C clients. Event filtering uses the actual
callbacks. Checks for raw redaction apply before that filter.

### Transactional creation and existing indexes

[Wire histories](interface.md#first-statements-and-catalog-visibility)
at `4869e5fee` covered collection and index eligibility, implicit
creation and observation after commit or abort. On contract
`9054f4decfb9bad4` (`082a020e9`), 1,357 offline tests passed. The
independent MongoDB 8.0 run passed 41 of 47 histories and 423
of 487 steps. Six failures affect `txn.catalog_recreate` and
`txn.catalog_automatic`, with 58 dependent steps left unchecked.
Both conditions remain mandatory.

Mako `74600e3a8` lets the catalog resolve identical declarations
and checks the original snapshot and private data before adding a
new index. The two independent `--suite transaction-catalog` runs
on tree `308ab633f116` each passed 47 histories and 487 steps with
those two questions still open. Six Rust storage tests passed,
including the new test on both backends. Formatting and Clippy
passed for mako-mongodb.

### Full checkpoint through runner coverage

Contract `e15616f7974cd1c9` at `7e69d1e68` on tree `7c0676fc2d84`
pins 1,335 documents and libmongoc 2.6.1. All 1,350 offline checks
passed. The deployment adapter was `dfc40c15db1df765`. The 2,637
source histories include shared setup and scripted peers. Each
deployment runs applicable histories plus its own setup. No profile
was blocked. The [later transactional creation changes](#transactional-creation-and-existing-indexes)
have their own focused verdicts.

- Memory Mako passed 2,622 histories and 21,655 steps in 462.096
  seconds. It excluded 56 histories and repeated 160 bootstraps.
  There are 65 mandatory reviews and 19 other questions.
- Durable Mako passed 2,695 histories and 22,685 steps in 478.986
  seconds. It repeated 177 bootstraps. There are 67 mandatory
  reviews and 20 other questions.
- Independent MongoDB validation passed 2,577 of 2,695 histories
  and 22,359 of 22,685 steps in 671.651 seconds. Each of 118
  failures involved at least one of 60 mandatory rules. Another 208
  steps depended on them. All 67 reviews and 20 questions stay open.
- Libmongoc passed 17 local and 112 of 119 private peer programs in
  27.326 seconds, including 11.897 seconds of preparation. The
  [unused client pool](interface.md#initial-pool-state) ran against
  a silent listener. Seven failures still cover five mandatory
  questions on metadata, exhaust and ordered batch interruption.

### Connection pool interruption and script waits

Contract `7d70cb4f8b2b2502` at `64602aa32` pins 1,337 documents,
libmongoc 2.6.1 and separate observer dependencies. Both manifest
exports matched. The [pool observer](README.md#pool-events) checks
the last six ordinary published cases without public callbacks in the
C driver. This gives all 910 ordinary cases at least one specified
history. It leaves 30 assertion locations open and 470 partial.

A first Mako run of the earlier pool contract `b080a56eb401a169`
failed to apply the required monitor delay during all three worker
operations. The [script clauses](interface.md#server-side-javascript)
now include a synchronous predicate wait, time limit and readback.
Mako `3d1b759fe` preserves interruption while native code is sleeping.
Six focused Rust tests, formatting, lint and 1,364 offline checks passed.

- Memory Mako passed all 37 scripting histories and 106 steps. Its
  pool run passed 9 histories and 18 steps in 20.628 seconds.
- Durable Mako passed all 37 scripting histories and 106 steps. Its
  pool run passed 9 histories and 18 steps in 20.288 seconds.
- Independent MongoDB 8.0 validation passed 37 scripting histories
  and 106 steps. Its pool run passed 9 histories and 18 steps in
  24.263 seconds.

The pool counts include three independent replica bootstraps. Scripting
keeps the separate `script.scalar_init` question with two probes. Each
scripting run exited 3. The successful pools only describe the six
observer programs and their private deployment setup.

### Public pool assertions

At `13128c37d`, contract `81b45676fb260740` has 2,704 locked
histories. Both manifest exports matched. All 1,372 offline checks
passed. Of the 8,705 published assertion locations, 4,390 have complete
mappings and 469 remain partial. Zero are open. The 3,844 gated
assertions and two ignored assertions retain those dispositions.

The [separate observer gate](README.md#pool-events) now covers 20
programs. Six have their own source cases. Fourteen supplement precise
locations on cases with primary C histories. The supplemental results
retain the public observer's identity and do not change the C audit.

- Memory Mako passed 25 applicable histories and 43 steps in 35.339
  seconds. The voter bootstrap and election require durable storage.
- Durable Mako passed 27 histories and 52 steps in 33.499 seconds.
- Independent MongoDB validation passed 27 histories and 52 steps
  in 51.402 seconds.

Counts include private replica and voter setup. Both three-voter runs
keep [the equal-period question](interface.md#rediscovery-after-primary-stepdown)
as `client.pool_election` and exit 3. Each run checks the published
overload labels, checkout pairs, clear counts, recovery writes and
initial listener control. The public event checks leave server-side
fault installation partial.

### Full checkpoint with public pool coverage

Contract `81b45676fb260740` at `13128c37d` on tree `5f9c89bfd386`
pins 1,337 documents and libmongoc 2.6.1. The manifest locks 2,704
histories across the default deployments, supplemental pool programs
and private peers. All 1,372 offline tests passed. The deployment
adapter digest starts with `acaec03b4f0756c`. No profile was blocked.

- Memory Mako passed 2,669 histories and 22,103 steps in 464.743
  seconds. It excluded 56 histories and repeated 160 bootstraps.
  Keep 67 mandatory rules and 19 other questions under review.
- Durable Mako passed 2,742 histories and 23,133 steps in 479.323
  seconds. It repeated 177 bootstraps. Keep 69 mandatory rules
  and 20 other questions under review.
- Independent MongoDB validation passed 2,617 of 2,742 histories
  and 22,741 of 23,133 steps in 671.771 seconds. It repeated 177
  bootstraps. All 125 failures involved at least one of 62
  mandatory reviews. Another 267 steps depended on those failures.
  All 69 reviews and 20 questions stay open.
- Libmongoc passed 17 local and 112 of 119 private peer programs.
  The 27.501 seconds include 11.768 seconds of preparation. Seven
  failures cover the five outstanding readings on ordered batch
  interruption, exhaust and metadata.
- The [public pool gate](#public-pool-assertions) used the same
  contract. Keep its observer, profile-specific exclusions and
  equal-period source question separate.

These reports predate the opt-in test controls. Record each focused
run against its own locked contract until the next full checkpoint.

### Private server test controls

Contract `0fe4d25a0d5ec739` at `16b1fab4c` pins 1,338 documents and
libmongoc 2.6.1. The Git revision and digest of the server project's
[failCommand guide](interface.md#server-test-controls) reproduced
in a clean cache. Two manifest exports agreed on 2,718 histories.
All 1,379 offline checks passed.

The opt-in [failpoint suite](README.md#test-commands) tests a
private control connection and independent workers. The ordinary
case checks rejection. Thirteen test-enabled processes cover count
thresholds, cancellation-safe delays, handshake selection, label
overrides, connection closure, readback and replacement.

- Memory Mako passed 14 histories and 85 steps in 2.434 seconds.
- Durable Mako passed 14 histories and 85 steps in 1.129 seconds.
- Independent MongoDB validation passed 14 histories and 85 steps
  in 13.570 seconds.

The Mako code is the staged tree `da43cfee912b`. All five focused
Rust tests passed, including concurrent budget consumption. Formatting
and lint passed. This establishes the server controls in isolation.
The published driver cases still require their own successful
installation, operation and cleanup checks on applicable profiles.

### Server installation for backpressure

Contract `7521574c41a9bafd` at `03731cb40` links each of 103
backpressure and nine transaction cases to a
[server-side installation](interface.md#published-server-faults).
The two exports agree on 2,831 histories. All 1,385 offline checks
pass. Of 8,705 assertion sites, 4,502 have complete source mappings,
357 have partial mappings, 3,844 are gated and two ignore results.

The first contract `04457176bc677337` required an int64 count.
Independent MongoDB validation failed 112 installation checks.
The guide's example adds one to a cumulative integer and assigns
no fixed width. The private wire model already used an integral
number. Apply the same domain to the baseline and require the
exact increase. Retain int64 obligations for transaction numbers
and other fields with explicit width requirements.

Each independent `server-faults` run used tree `b8fbc30e928a`
and passed 113 histories including bootstrap and all 850 steps.

- Memory Mako took 25.211 seconds.
- Durable Mako took 27.093 seconds.
- MongoDB validation took 24.848 seconds.

The ordinary relay programs, server controls and pool observers
remain separate. A successful control run applies only to its
specified operation and deployment.

### Native lookup and session interruptions

Contract `4e2ffc3bb033fc80` at `6c5291434` adds 32 GridFS
lookups, five runner reads, an explicit dirty session and two
interrupted first transaction statements. Re-extraction verified
1,338 documents and libmongoc 2.6.1. Two seeds agreed on 2,871
histories and 1,388 offline checks passed. The individual site
inventory now has 4,542 complete and 317 partial mappings.

The expanded [server fault suite](README.md#server-faults) at
tree `53e27ca30e9d` passed 153 histories and 1,279 steps on each
independent target. This includes the private replica bootstrap.

- Memory Mako took 42.139 seconds.
- Durable Mako took 46.621 seconds.
- Independent MongoDB validation took 38.854 seconds.

One control client retains its defaults when a second client
disables retries. Metadata lookup failures must stop before
chunks. In the dirty-session case setup and readback use a separate
client and leave the application's server session pool undisturbed.

### Standalone acknowledgment effects

Contract `40742ef9dbeee152` at `4f949d117` adds 28 standalone
server installations. Re-extraction verified 1,338 documents and
libmongoc 2.6.1. Two manifest exports agreed on 2,899 histories.
All 1,390 offline checks passed. The assertion inventory has 4,570
complete and 289 partial mappings.

One database-drop adapter check required a relay marker. Allow the
reviewed server observer on the same reserved disposable database.
Mako also missed two aggregation outputs and one map-reduce output
under `client.fault_concern`. Select the command's collection-writing
form before consuming a skip or entry. No expectation changed.

Each independent run passed 181 histories and 1,468 steps.

- MongoDB validation used tree `0dd33d8fed99` and took 64.104 seconds.
- Memory Mako used tree `c3cd420c2ab4` and took 50.267 seconds.
- Durable Mako used the same tree and took 45.917 seconds.

Five focused Rust tests, formatting and crate lint passed.
The server fixture includes both successful command callbacks
and C acknowledgment errors. Verify postconditions with a fresh
read where required, including the file after a metadata error.

### Native retryable write attempts

Contract `2855269160dea0cc` at `01464036f` covers 13 retryable
write installations, including two labeled failures, a disabled
retry, application-level bulk errors and repeated acknowledgments.
1,393 offline checks passed. Both exports agreed on 2,912 histories.
The site inventory has 4,583 complete and 276 partial mappings.

The first model `139cb79a5ae4d9b7` enabled the collection bulk
fault before the initial insert. The independent check failed on
setup. The unified runner requires the published initial documents
before the first operation. Load them with a separate majority
client. Check the first eligible command explicitly.

Tree `be17e7e41d80` passed 194 histories and 1,560 steps per target.

- Memory Mako took 56.689 seconds.
- Durable Mako took 54.517 seconds.
- Independent MongoDB validation took 71.440 seconds.

These checks cover the named `failCommand` inputs. The separate
transactional write fault and lost-reply controls remain open.

### Native change stream controls

Contract `e56340700b218978` at `de03f5742` includes six published
change stream examples and the runner's two-connection-loss case.
The stable exports agree on 2,919 histories and all 1,395 offline
checks passed. The assertion inventory now records 4,590 complete
source mappings and 269 partial ones.

On tree `19b02f1b76c4`, each target passed the expanded
[server-faults](README.md#server-faults) group of 201 histories
and 1,669 steps.

- Memory Mako took 56.674 seconds.
- Durable Mako took 54.438 seconds.
- Independent MongoDB validation took 70.922 seconds.

The selected controller is the source's writer or application
client. Success requires the server's entry count, cached token
links, reopen sequence and delivered events. Among the 537 change
stream sites 368 are modeled, 154 are gated and 15 require targeted
failure after cursor checkout.

### Session-targeted faults on two routers

Contract `0d93bf9525a50faf` at `28e1ec8ae` locks 2,982 histories.
There are 4,654 fully mapped sites and 205 partial ones. Two C runner
aliases reuse the same published inputs for 64 targeted fault sites
in 62 application histories. All 1,400 offline checks passed.

Both Mako profiles originally failed step 12 of the two-router setup.
The other router spent the selected router's ping budget. The listener
now owns its control state. Selection and cleanup use the pinned
server id even if the session loses its pin before teardown.
The [router-faults](README.md#router-faults) checks include command
and error labels, pin transitions, recovery identity and stored effects.

- Memory Mako passed 63 histories and 970 steps in 2.184 seconds.
- Durable Mako passed 63 histories and 970 steps in 2.706 seconds.
- Independent MongoDB validation passed 63 histories and 970 steps
  in 6.291 seconds.

The Mako tree was `6af086df9ca0`. All 45 focused unit tests passed
alongside formatting and clippy. These test controls do not certify
real router loss or multi-shard commit recovery.

### Retryable writes interrupted at commit

Contract `fdd947d6ff7e24dd` at `0d67934ac` added 37 C programs for
40 source sites. Both Mako profiles initially stopped at setup
step 5. Mako now selects the [primary test point](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/unified-test-format/unified-test-format.md#L3380-L3396)
only on new eligible mutations. An exception drops the staged change.
A lost reply after publication leaves the result available on replay.
All 11 focused Rust tests, formatting and clippy passed.

The initial independent MongoDB run failed the permanent insert
counter before the final documents were checked. Contract
`8432dac00effca98` at `35c454f2a` keeps the counter exact, reads
the documents first and requires a socket error on each failed
attempt. Both exports matched on 3,019 histories and all 1,403 offline
checks passed. Of 8,705 assertion sites, 4,694 are modeled, 165
partial, 3,844 gated and two ignored.

On tree `a63f4326b236` the [server-faults](README.md#server-faults)
results were as follows.

- Memory Mako passed 238 histories and 2,079 steps in 85.808 seconds.
- Durable Mako passed 238 histories and 2,079 steps in 84.722 seconds.
- Independent MongoDB validation passed 237 of 238 histories and
  2,078 of 2,079 steps in 99.544 seconds. Only the final counter
  failed on `native-driver-published_retry_insertmany_2`. Both
  attempts failed with socket errors and the collection was
  unchanged. No dependent step was skipped.
- The memory failpoints regression passed 14 histories and 85 steps.
  The durable router-faults regression passed 63 and 970.

Keep `client.fault_insert_entries` mandatory on all three targets.
The [insert grouping guidance](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/retryable-writes/tests/README.md#L53-L63)
does not specify a unique entry count for a repeatedly rejected
group. This question is separate from the application result.

### Failures after change stream cursor checkout

Contract `754144e75eac8127` at `878cb8527` locks 3,034 histories
and passed 1,405 offline checks. It links the remaining 15 ordinary
change stream installation sites to the [server checks](interface.md#published-server-faults).
Of 537 change stream assertion sites, 383 are mapped and 154 gated.
Across all families, 4,709 are modeled and 150 partial.

Both Mako profiles initially failed replica setup at step 22.
On tree `c11ef8d8d40e` at `836ebba23`, 15 focused tests passed with
formatting and clippy. The private [server-faults](README.md#server-faults)
suite checked a missing cursor, the error on the first valid continuation,
the matching failed callback and recovery from the saved position.

- Memory Mako passed 253 histories and 2,279 steps in 87.741 seconds.
- Durable Mako passed 253 histories and 2,279 steps in 86.220 seconds.
- Independent MongoDB validation passed 252 histories and 2,278 steps
  in 102.217 seconds. The only failure was the
  [grouped insert counter](#retryable-writes-interrupted-at-commit).

The insert review remains mandatory for all targets. The 8.0
version gate still excludes the older StaleShardVersion example.
Cross-shard resumption and disposal on the server remain separate
questions.

### Standalone CRUD failures and readback

The nine [CRUD controls](mongo80/server_crud.py) at `d8c8dea28`
include collection writes, collection and client bulk requests,
a successful write with an acknowledgment error, and disabled
count retries. Check the real application result, command callbacks
and stored documents independently. Contract `499f68d96d9dbe33`
locked 3,043 histories. All 1,407 offline checks passed.

- Memory Mako passed 262 histories and 2,326 steps in 88.412 seconds.
- Durable Mako passed 262 histories and 2,326 steps in 85.912 seconds.
- Independent MongoDB validation passed 261 histories and 2,325
  steps in 107.768 seconds. The grouped insert count remains under
  mandatory review. Every CRUD control passed.

Of 1,248 CRUD assertion sites, 825 are mapped, 414 gated and nine
partial. Review the remaining view setup, alternative matches and
bulk event replies separately.

### Full checkpoint with checked out streams

Contract `754144e75eac8127` at `836ebba23` on tree `c11ef8d8d40e`
locks 3,034 histories, including the separate fault controls, pool
programs and private peers. It pins 1,338 documents and libmongoc
2.6.1. All 1,405 offline tests passed. The deployment adapter digest
starts with `3a64bf760c7b1cb`. No profile was blocked.

- Memory Mako passed 2,669 histories and 22,103 steps in 460.152
  seconds. It excluded 56 histories and repeated 160 bootstraps.
  Keep 67 mandatory rules and 19 other questions under review.
- Durable Mako passed 2,742 histories and 23,133 steps in 480.871
  seconds. It repeated 177 bootstraps. Keep 69 mandatory rules
  and 20 other questions under review.
- Independent MongoDB validation passed 2,617 of 2,742 histories
  and 22,741 of 23,133 steps in 671.911 seconds. It repeated
  177 bootstraps. Each of the 125 failures involved at least one
  of 62 mandatory reviews. Another 267 steps depended on those
  failures. All 69 mandatory reviews and 20 other questions stay open.
- Libmongoc passed 17 local and 112 of 119 private peer programs.
  The 27.86 seconds include 12.24 seconds of preparation. Seven
  failures cover ordered batch interruption, exhaust and three
  metadata obligations.

The default deployments exclude the [pool](#public-pool-assertions),
[router](#session-targeted-faults-on-two-routers) and
[server fault](#failures-after-change-stream-cursor-checkout)
suites. Each separate verdict names its own contract and population.

### Implicit sessions under installed faults

Contract `e1b462c71adaccfd` at `19ed47b92` adds five
[implicit read retries and an insert acknowledgment retry](mongo80/server_implicit.py).
The insert takes one document. The driver writes the order flag
itself. Check this field on each attempt, both successful callbacks,
the labeled error on the first, the final acknowledgment and the
single stored effect. Each read verifies the two requests, error,
cursor result and session reuse. All 1,409 offline tests passed.
The lock contains 3,049 histories.

- Memory Mako passed 268 histories and 2,357 steps in 91.344 seconds.
- Durable Mako passed 268 histories and 2,357 steps in 90.086 seconds.
- Independent MongoDB validation passed 267 histories and 2,356
  steps in 109.043 seconds. The sole failed step concerns the
  [grouped insert counter](#retryable-writes-interrupted-at-commit).
  All six new histories passed.

The counter review prevents a clean verdict even for a passing run.

### Bulk result callbacks and count view setup

At `a801e2806`, contract `80dd1407c94f40df` separates the command
success callback from the public result of each sorted collection
bulk. The estimated count view now issues and observes the drop
before creating the view and counting it. The C setup helper
preserves a native namespace error. Of 1,248 CRUD assertion sites,
832 are mapped and 414 are gated. The two remaining partial checks
are the result and outcome of the [unsorted array update](mongo80/collection_bulk.py).

All 1,411 offline tests passed. Each of the following targets
passed all 16 published bulk histories with 327 steps and all
12 published read histories with 48 steps, including setup.

| Target | Published bulk seconds | Published read seconds |
|---|---:|---:|
| Memory Mako | 0.355 | 0.578 |
| Durable Mako | 0.401 | 0.397 |
| Independent MongoDB | 1.142 | 6.846 |

### Discovery controls before checkout

Contract `5ffb9f8138fa2c48` at `94c987c8e` separates [server
installation](interface.md#installed-discovery-faults) from the
published selection and heartbeat peers. Mako at `9dd805f54`
recognizes the two legacy greeting spellings in the application
filter. Nine Rust control tests, formatting and Clippy passed.
The manifest contains 3,056 histories. All 1,414 offline tests
passed, including the distinction between primary peer checks and
secondary server evidence.

The opt-in `discovery-faults` suite includes two private bootstraps
and seven pool programs. All nine histories and 125 steps passed
on each independent target. Memory Mako took 8.881 seconds, durable
Mako 8.406 seconds and MongoDB 17.664 seconds. No profile was blocked.
Keep the optional connection identifier checks separate.

### Recovery with installed discovery faults

The [19 recovery histories](mongo80/server_recovery.py) at
`03fe8782f` added monitor, application and concurrent operations.
The first polling adapter could install the fault before the
driver's separate round-trip monitor connected. At `12e06e005`,
contract `fc66fce1195b3ba7` requires proof of the initial poll
before installation. The four polling programs use a passive
observer, require exactly three application sockets and retain
the one-entry requirement. The lock contains 3,075 histories.
All 1,415 offline tests passed.

The entire `discovery-faults` suite passed 28 histories and 387
steps per target. Memory Mako took 36.336 seconds, durable Mako
34.710 seconds and independent MongoDB validation 56.922 seconds.
The separate CMAP, timing and socket assertions retain their
own witnesses and limitations.

### Server installation for public pool observers

The six [pool programs](mongo80/pool_faults.py) at `b8be11461`
exercise seven published control operations, including the explicit
disable between two pings. At `52ace1dd8` the adapter converts
PyMongo's Int64 counter to a contract int64 through a checked
integer conversion. Preserve the original width. Contract
`053691d6932a5d3f` locks 3,081 histories. All 1,418 offline
checks passed.

Every target passed nine histories and 84 steps, including the
three isolated replica bootstraps. Memory Mako took 21.877 seconds,
durable Mako 21.499 seconds and independent MongoDB validation
26.139 seconds. The observer can report background reconnects for
the intentional handshake closures. Each case requires the public
events and counter checks. These six cases retain their libmongoc
runner exclusions and their separate relay observations.

### Installed log filters

Contract `39d3f0fde1350abc` at `866b215a9` added five argument-free
filter probes to `server-faults`. Each private Mako run passed all 273
histories and 2,377 steps. The MongoDB run passed 267 histories and
2,366 steps. In addition to the existing insertion counter question,
three probes lacked the required socket classification and two
account-related failures withheld details. The corresponding five
cleanup assertions could not run. Investigate request validity and
fault eligibility in the sources. These probes do not execute any
account operation from the example scripts. The independent driver
redaction checks remain separate.

### Pool lifecycle and metadata

On contract `329711badd188fba`, code `116132a76`, the pool event
suite passed 27 histories and 45 steps in memory, and 29 histories
and 54 steps on each of durable Mako and MongoDB. The latter runs
retain the election source question. The two new programs require
connection creation and readiness, then check the socket identifier
for checkout and return through the metadata append. The dedicated
C metadata checks remain independent.

### Published argument shapes for log filters

The pinned [logging examples](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/tests/json/command-logging-and-monitoring/logging/redacted-commands.json)
supply arguments in all five network failures. The earlier numeric
placeholder omitted them, including the required user name strings.
Contract `46d0bbe321335d86` at `b3db36256` preserves the ordered
fields and BSON types with inert arguments and runtime-only passwords.
It retains all stream, redaction and counter expectations. Each target
passed these five programs. Both Mako modes passed 273/273 histories
and 2,377/2,377 steps. MongoDB passed 272/273 and 2,376/2,377.
Only the grouped insertion counter remains under review in this gate.

### Public recovery notifications

Contract `71fbe4884d8e3bd2` at `377062fb0` covers 14 pool-clear
waits and exact counts across nine published recovery schedules.
The observer uses PyMongo 4.20.3 on private processes. Each target
passed 19/19 histories and 144/144 steps in `pool-faults`, including
five replica initializations. The separate `pool-events` run passed
28/28 and 46/46 in memory, and 30/30 and 55/55 on durable Mako
and MongoDB. The latter two retain the existing election review.
The primary C observations in these nine examples retain the
socket-identity limitation.

### Full checkpoint with connection lifecycle checks

Contract `329711badd188fba` at `116132a76` on tree `5d196f1d02c1`
locks 3,088 histories. The deployment adapter starts with
`e75729ecf26b2451`. All 1,420 offline tests passed and no profile
was blocked. The default run excludes the independent pool and server
control suites.

| Deployment | Passed histories | Passed steps | Seconds | Additional bootstraps |
| --- | --- | --- | --- | --- |
| Memory Mako | 2,669 / 2,669 | 22,104 / 22,104 | 463.206 | 160 |
| Durable Mako | 2,742 / 2,742 | 23,134 / 23,134 | 482.028 | 177 |
| MongoDB 8.0.38 | 2,618 / 2,742 | 22,744 / 23,134 | 671.719 | 177 |

Memory excludes 56 histories and has 67 mandatory reviews and 19
other questions. The two other deployments have 69 mandatory reviews
and 20 other questions each. All 124 MongoDB failures concern 62
mandatory reviews. Another 266 steps depended on the failures.
`internal_diagnostics` varied between the last two reference runs.
Keep the review open. One passing sample cannot resolve a source
question.

Libmongoc 2.6.1 passed 17 local checks and 112 of 119 private peer
programs in 28.063 seconds including 12.556 seconds of preparation.
The seven failed programs concern ordered split batches, exhaust
and three metadata rules.

### Public connection identifiers

Contract `fa225ded290ea7cb` at `1ebd8672d` locks 3,105 histories
and passed 1,425 offline checks. The two command and six heartbeat
programs cover 21 published assertions. Only the public Python
observer supplies the required identifiers. Keep the original C
runner exclusions and independent operation checks.

- `pool-events` passed 33/33 histories and 58/58 steps in memory.
  Durable Mako and MongoDB each passed 37/37 and 76/76. Both
  retain the election question.
- `pool-faults` passed 24/24 histories and 195/195 steps on each
  target, including six replica setups and one router setup.
  Failed heartbeats require the matching topology, a driver ID,
  a failure record and an advance in the server entry count.

### Public downloads and a second client

On contract `d120e8d29ab14510`, code `9b1a00888`, the driver helper
suite passed 38/38 histories and 491/491 steps on all three targets.
The 19 published downloads use 19 fresh replica setups. The by-name
helper checks exact bytes and errors in 17 cases. Four cases check
both client settings and the event window with retries disabled.
All 1,428 offline tests passed. The deployment times, including
startup, were 115.302 seconds for memory, 114.510 seconds for durable
and 56.157 seconds for the independent reference run. Several
individual deployments consumed whole ten-second intervals.
Investigate shorter heartbeat intervals in these isolated clients.

### Private client timing check

Commit `0d179f8e3` set the private download clients' heartbeat interval
to 500 ms. It changed neither the contract `d120e8d29ab14510` nor any
of the 491 assertions and setup steps. Each deployment run passed all
38 histories. The following seconds include target startup and exclude
the offline checks.

| Target | Previous interval | 500 ms interval | Longest group at 500 ms |
| --- | ---: | ---: | ---: |
| Memory Mako | 115.302 | 10.836 | 1.147 |
| Durable Mako | 114.510 | 9.999 | 1.096 |
| MongoDB | 56.157 | 37.077 | 2.093 |

These are individual development runs. Retain the source-specific
heartbeat settings in the discovery and pool tests.

### Direct bucket and index helpers

Contract `6d00b3fba96f4738` at `dc507d1f3` passed 1,430 offline tests.
The helper suite now exercises 26 public operations on independent
deployments. Each target passed all 46 histories and 502 steps,
including the replica initializations. The seven new programs check
two bucket rename outcomes, three file write concern errors, a
wildcard drop with a concern error and a causal drop. Every affected
collection or index catalog is read back. Deployment times were
11.792 seconds in memory, 10.315 seconds on durable Mako and 44.483
seconds on the reference run.

### Optional methods under overload

Commit `42aed13a5` froze 3,140 histories on contract `694851faa0ca677e`
with harness `cde56b3d3d2aa1d`. The two Rust unit tests and Clippy
passed. Each staged run passed 1,435 offline checks. The 35 public
helper programs ran on private deployments with 29 bootstraps.

| Independent driver helper run | Histories | Steps |
| --- | ---: | ---: |
| Mako memory | 64/64 | 745/745 |
| Mako durable | 64/64 | 745/745 |
| MongoDB 8.0.38 | 64/64 | 745/745 |

The [Rust observer](../../../tests/mongodb/contract/rust-observer/src/main.rs)
uses the public collection methods on driver 3.11.0. Nine programs
checked the callback pairs, error labels, returned value or server
error, fault entry count and readback. The C programs keep their
own API scope. Of 8,705 assertion sites, 4,846 have full source
mappings and 13 have partial checks. The 3,844 gated sites and
two explicitly ignored operations are unchanged.

### Public exception on the pinned router

Commit `ef4950e26` passed 1,437 offline checks, with contract
`43a3c5bf7085edd6` and harness `7a03086354fd102`. Separate helper
runs passed 66 histories and 768 steps each on Mako memory, Mako
durable and MongoDB 8.0.38. One new transaction supplied two
published error checks. The command event alone cannot establish
this public exception. The full C session and server installation
histories remain independent.

### Public map-reduce method

On commit `e5c7570b2`, contract `909169bd9582d87d` and harness
`10f321ee5355e17`, each of three independent driver helper runs
passed 1,441 offline checks and all 769 steps in 67 histories.
Mako memory, Mako durable and MongoDB 8.0.38 each exercised the
legacy method. The isolated PyMongo 3.13.0 observer checked the
error and a separate current client verified the input and output.

The Rust observer built in 0.76–0.77 seconds for the two Mako runs
after filtering the private PCRE2 and ICU search paths. Switching
between build environments had previously triggered a dependency
rebuild of about 34 seconds. These timings use a warm registry and
target cache and exclude the offline suite.

### Exact published assertions

Commit `a8dc2df2f` froze contract `b31155a1f0cfb302` with harness
`d64e678aad9fe39`. Independent `published-examples` runs on Mako
memory, Mako durable and MongoDB 8.0.38 each passed 1,445 offline
checks, five histories, 77 API steps and all ten literal assertions.
These were four existing histories with one replica bootstrap.
The [API and example predicates](README.md#exact-published-examples)
remain separate. A legal alternate order can satisfy the API while
the exact example requires review.

The 8,705-site inventory now has 4,859 modeled sites, 3,844 gated
sites and two explicit ignores. No selected site lacks a full
source mapping. This measures traceability for the pinned examples.
It grants no additional C API support, topology coverage or release
approval.

### Full checkpoint with parallel offline checks

Commit `ddec71b7c` froze 3,142 histories on contract `b31155a1f0cfb302`
and harness `d50b21f4c1bc71b1`. Each default run passed 1,449 offline
tests from 247 modules using six workers in 9.573 to 10.588 seconds.
All ten literal examples matched on each target. The times in the table
include deployment startup and exclude offline tests and builds.
Specialist suites have separate results.

| Deployment | Passed histories | Passed steps | Seconds | Additional bootstraps |
| --- | --- | --- | --- | --- |
| Memory Mako | 2,669 / 2,669 | 22,104 / 22,104 | 460.861 | 160 |
| Durable Mako | 2,742 / 2,742 | 23,134 / 23,134 | 477.266 | 177 |
| MongoDB 8.0.38 | 2,617 / 2,742 | 22,742 / 23,134 | 671.784 | 177 |

Memory excludes 56 histories and retains 67 mandatory reviews and
19 other questions. Durable Mako and MongoDB each retain 69 mandatory
reviews and 20 other questions. All 125 failing MongoDB histories
involve 62 mandatory reviews. The additional 267 steps depended on
failed prerequisites. Both Mako verdicts still require source review.

The independent C driver gate took 30.313 seconds including 14.355
seconds of preparation. Libmongoc 2.6.1 passed 17/17 local and
112/119 private peer programs. The seven failures involve three
ordered batch cases, one exhaust case and three metadata cases.

### One remote participant

Contract `46fb0bebc3f24358` at `061dfc920` has 3,148 locked histories
and passed 1,453 offline checks. Four wire histories and two C
programs exercise the
[second shard](interface.md#transactions-on-the-second-shard).
Each deployment also ran the cluster bootstrap. MongoDB 8.0.38
passed 7/7 histories and 166/166 steps in 4.206 seconds.

In Mako the router initially rejected remote transactions at admission.
Commit `159e68209` retains the remote participant with its session,
rechecks placement at commit and forwards the original acknowledgment.
The memory run passed 7/7 histories and 166/166 steps in 0.750 seconds.
Durable Mako passed 7/7 and 166/166 in 0.830 seconds. Clippy and ten
focused unit tests passed. They cover a missing member, a changed
owner and rejection of an attempt to redirect a write by token.

In memory, `router-transactions` passed 7/7 histories and 78/78
steps. The `owners` run passed 13/13 histories and 179/179 steps.
It retains the mandatory review of `owners.wait_balancer`.
Multiple participants, interrupted publication and recovery after
router loss require separate evidence.

### Two participants with at most one writer

The fast regression on `159e68209` passed 2,615 histories, 21,696 steps
and ten literal examples in memory. Source reviews still block release.

Commit `c6b33bd00` froze 3,154 histories on contract
`c2af0de54a870f16`. All 1,455 offline tests passed. Six
[shared snapshot histories](interface.md#a-snapshot-across-two-primary-shards)
interleave an outside update before the transaction first reads the
second database. Two read-only commits, two commits after writing
and two aborts cover both shard orders.

The independent MongoDB 8.0.38 run passed 13/13 histories and
338/338 steps in 4.580 seconds. Mako initially rejected the second
participant. With `08278104d` memory passed 13/13 and 338/338 in
1.379 seconds. Durable Mako passed 13/13 and 338/338 in 1.606 seconds.
The gate also passed eleven Rust tests and Clippy. The memory
transaction suite passed 87/87 and 1,139/1,139. Two catalog rules
remain under mandatory review. The interruption suite passed
3/3 and 38/38.

The Mako implementation checks that the local snapshot remains current
while sampling the data member's applied time. It requires a simple
snapshot concern for a second participant. It rejects a second writer
until a durable decision protocol is available. No two-writer or crash
recovery credit follows from the single-writer checks.

### Two writers and a repeated commit

Commit `80a2a6688` froze contract `7493cb410d1e62ef`, with 3,158
histories and 1,457 passing offline checks. The four
[transfer histories](interface.md#a-transfer-with-two-writers)
use two existing unsharded collections, one per database. Each
direction covers a majority commit and a repeat, plus an abort.

MongoDB 8.0.38 passed all 17 histories and 460 steps in 5.103 seconds.
The second update initially reached the multiple-writer guard on Mako.
At `9efaf3039`, memory passed 17/17 and 460/460 in 1.887 seconds.
Durable Mako passed 17/17 and 460/460 in 2.188 seconds. Clippy and
16 focused Rust tests passed. They include reopening both roles,
discarding incomplete storage batches, a repeated completion after
reopen, conflicting identities and a prepared write fence.

The [paired implementation](../../../crates/mako-mongodb/src/router/peer/decision.rs)
allows one decision in progress, one config shard and one startup-approved
data shard. It uses a private [prepared record](../../../crates/mako-mongodb/src/storage/distributed.rs)
bounded by the BSON document limit. The participant confirms the
result by contacting its configured coordinator. Recovery runs on
access and can block progress while the other member is unavailable.
The unit tests exercise individual storage boundaries. A coordinated
process interruption needs separate evidence. No additional topology,
DDL, collection type or prepared counter coverage follows from this run.

### Restarting both members

The six private deployments on `2eda1a00a` used contract
`fc984d86fda1d06a` with 3,164 histories. Each run passed 1,459
offline tests. Durable Mako passed all 12 histories including
bootstraps and 336 steps in 0.429 seconds. The independent MongoDB
8.0.38 check passed 12/12 and 336/336 in 8.134 seconds.
The [recovery histories](interface.md#recovery-of-a-two-shard-transfer)
test process loss before any terminal command, after acknowledged
abort or after acknowledged commit. The two committed cases reacquire
the outcome on a new router. An unanswered commit remains separate.

### Public two-writer calls

Contract `a90c8082324456f5`, commit `2f44d035d`, locked 3,168 histories
and passed 1,460 offline tests. Each deployment ran one bootstrap,
fourteen wire histories and six C programs, including the four
[public transfers](interface.md#c-driver-transfer-across-databases).
Memory Mako passed 21/21 and 572/572 in 2.775 seconds. Durable
Mako passed 21/21 and 572/572 in 2.837 seconds. The independent
MongoDB check passed 21/21 and 572/572 in 5.429 seconds.
The C options adapter accepts a majority concern alongside the
existing numeric write levels.

### Full checkpoint with distributed transaction checks

Commit `2f44d035d` froze 3,168 histories on contract `a90c8082324456f5`
and harness `0ed3dd08253d88a8`. All three runs passed 1,460 offline
tests from 248 modules using six workers in 9.337 to 10.601 seconds.
All ten literal examples matched on each target. Times include startup
and exclude builds and offline tests. Specialist suites run separately.

| Deployment | Passed histories | Passed steps | Seconds | Additional bootstraps |
| --- | --- | --- | --- | --- |
| Memory Mako | 2,689 / 2,689 | 22,658 / 22,658 | 463.529 | 160 |
| Durable Mako | 2,774 / 2,774 | 24,024 / 24,024 | 482.068 | 183 |
| MongoDB 8.0.38 | 2,650 / 2,774 | 23,634 / 24,024 | 675.824 | 183 |

Memory excludes 62 histories and retains 67 mandatory reviews and
19 other questions. Durable Mako and MongoDB each retain 69 mandatory
reviews and 20 other questions. All 124 failing MongoDB histories
involve 62 mandatory reviews. Another 266 steps depended on failed
prerequisites. The `internal_diagnostics` outcome varied again and
remains open. Neither Mako profile has a clean verdict.

The C driver gate took 33.748 seconds including 17.798 seconds of
preparation. Libmongoc 2.6.1 passed 17/17 local programs and
112/119 private peer programs. Three ordered batch cases, one
exhaust case and three metadata cases still need review.

### Direct collection functions

Contract `879694c1cd12e3b8` at `70acb2ee2` adds six client programs
for ten more public C declarations. All 43 functions from the collection
header now have a modeled call. Across public headers, 443 of 769
declarations have an explicit call or a checked callback value.

On the `collection-api` suite, each independent run passed 1,467 offline
tests, seven histories including router setup and all 59 steps.
Execution took 0.269 seconds in memory, 0.197 seconds on durable Mako
and 2.695 seconds on MongoDB 8.0.38. This covers only the documented
choices of flags, indexes, inputs and return values.

### Caller-owned GridFS transfers

Contract `1fd1a603280ee375` at `6fa86cee3` adds 118 calls across five
whole-file transfers, including a missing file, source and destination
errors, retries and exact readback. All 12 bucket declarations and two
of the three public file stream declarations now have explicit calls.
All three independent runs passed 1,472 offline tests.

The enclosing `gridfs` suite passed 63/63 histories and 862/862 steps in
14.651 seconds in memory. The persistent profile includes one extra
restart history. Durable Mako passed 64/64 and 898/898 in 14.981 seconds.
MongoDB 8.0.38 passed 64/64 and 898/898 in 19.671 seconds. The partial
I/O and short write cases still need coverage.

### Transaction accounting

Contract `66a049751c642479` at `0e465136f` added ten router histories
sampling two member endpoints. The initial Mako runs passed setup and
stopped at the missing contacted participant counter in each case.
Each passed 168/324 steps. MongoDB 8.0.38 passed all 11 histories and
324 steps independently in 5.782 seconds.

Implementation `33e76e2b2` maintains separate router and member lifetimes,
tracks participant enrollment, records commit attempts and elapsed time
by class and counts entry into and resolution of the prepared state.
Each Mako profile passed all 11 histories and 324 steps in the frozen
suite. Execution took 1.990 seconds in memory and 2.409 seconds in the
durable profile. All runs passed 1,476 offline tests. The implementation
also passed 21 focused Rust tests, formatting and crate Clippy checks.
The memory regression passed 21/21 transaction histories and 572/572
steps. Durable restart coverage passed 12/12 and 336/336.

The checks do not establish commit request totals after completion,
recovery classification, empty transactions, abort cause breakdowns or
the lifetime of a prepared vote recovered on another process.

### Commit interruption at the application boundary

Contract `883b73ad69b640a7` at `cdae6f7d3` adds twelve transfers
covering all six request and reply loss schedules in each direction.
Each independent run passed 1,481 offline tests. With router setup
the `transfer-loss` suite passed 13/13 histories and 426/426 steps
on each deployment. Execution took 11.383 seconds in memory, 11.794
seconds on durable Mako and 15.328 seconds on MongoDB 8.0.38.

For every double loss, the public C call failed with unknown outcome,
the session was dirty and unpinned, and the caller's explicit retry
succeeded. Reads between the two calls distinguished unsent commits
from withheld successful replies. All final balances reflected one
transfer. No participant process was interrupted by this suite.

### Interrupting a transfer after dispatch

Commit `ae5256881` froze contract `b38f3b4bd55a8d97` with six
[interruption schedules](interface.md#interrupting-a-two-shard-commit).
The first independent source run stopped during router shutdown after
the voting processes had already exited. Commit `a5a7ae647` interrupts
the owned router after verifying those exits. Ordinary shutdown still
checks graceful termination. The updated harness `e911b866a941ab24`
passed all 1,487 offline tests. Each deployment below ran six fresh
bootstraps and six schedules.

Durable Mako passed 12/12 histories and 330/330 steps in 0.493 seconds.
All six snapshot reads found the starting balances intact. This run
provides no evidence of an interrupted durable commit decision.

MongoDB 8.0.38 passed 12/12 histories and 330/330 steps in 8.173 seconds.
Four snapshots found the original balances. Two found the transfer
once. Both branches are allowed by the model at every delay. The
timings alone cannot identify a prepare or a durable decision. Keep
deterministic checks at those boundaries open.

### Commit retry on a different router

Commit `433c89f88` froze [router recovery](interface.md#commit-recovery-on-another-router)
under `fab7aeebdc9c10dc`. Both Mako deployments initially passed
1/5 histories and 52/68 steps on two live routers. Durable Mako passed
10/12 histories and 324/340 steps after shard restarts. Every failed
sample lacked the required new `recoverWithToken` initiation.

Commit `39fbd71f7` records which listener handled each in-memory
decision. An explicit recovery of a committed session and number on
a new listener or following durable reload updates that router alone.
All 23 focused Rust tests, formatting and Clippy passed. The 1,491
offline tests passed. Memory and durable Mako each passed 5/5
histories and 68/68 steps. Durable Mako passed 12/12 histories
and 340/340 steps across restarts.

MongoDB 8.0.38 passed 5/5 histories and 68/68 steps on two routers.
After restarts one run passed 11/12 histories and 332/340 steps.
An extra single-shard initiation appeared on a replacement router.
The same frozen restart suite also passed 12/12 histories in a repeat.
Commit `8d2a176dc` retains the exact checks and puts
`route.recovered_count` under mandatory review on `fbd2029724f062a2`.
The new restart runs on durable Mako and on MongoDB 8.0.38 each
passed 340/340 steps and both returned 3.

### Full checkpoint with interrupted transfers

Commit `a5a7ae647` froze 3,207 histories on contract `b38f3b4bd55a8d97`
and harness `e911b866a941ab24`. All three runs passed 1,487 offline
tests from 253 modules using six workers in 10.625 to 10.842 seconds.
Each target matched all ten literal examples. Times include startup
and exclude builds and offline tests. Specialist suites run separately.

| Deployment | Passed histories | Passed steps | Seconds | Additional bootstraps |
| --- | --- | --- | --- | --- |
| Memory Mako | 2,722 / 2,722 | 23,541 / 23,541 | 480.889 | 160 |
| Durable Mako | 2,819 / 2,819 | 25,237 / 25,237 | 503.464 | 189 |
| MongoDB 8.0.38 | 2,695 / 2,819 | 24,847 / 25,237 | 698.772 | 189 |

Memory excluded 68 histories and retained 67 mandatory reviews and
19 other questions. Durable Mako and MongoDB each retained 69 mandatory
reviews and 20 other questions. Neither Mako profile has a clean verdict.
The 124 failing MongoDB histories involved 62 mandatory reviews and
blocked a further 266 steps. All 124 failure locations were also open
in the preceding full source check. The [recovery counter review](#commit-retry-on-a-different-router)
was introduced after this freeze.

The C driver gate ran 136 programs in 34.155 seconds including 18.528
seconds of preparation. Libmongoc 2.6.1 passed 17/17 local programs
and 112/119 private peer programs. Three ordered batch cases, one
exhaust case and three metadata cases still need review.

### Controlled interruption at durable commit boundaries

The [barrier contract](interface.md#known-commit-boundaries-on-durable-mako)
in `37904c12c` uses contract `c793654b597f068e`. Commit `77aaab993`
selects two zero-delay histories after full registry validation.
Commit `f0e437a9a` adds an opt-in coordinator example and includes
native dependencies in the container setup. The production executable
has no barrier option. All 1,496 offline checks and 23 focused Rust
tests passed, as did formatting and Clippy.

Harness `b9f22cfb59768e32` ran six schedules in 2.477 seconds and
passed all 330 public steps. Only the initial coordinator used
`40b9347b7654a8a3`. The data process and both reopened stores ran the
ordinary durable server `bddf5e54661be55c`. Both interruptions at a
private vote recovered (10, 10). All four interruptions after the
decision or the receipt recovered (7, 13). Each schedule verified
the exact sequence of barrier notifications. These are additional
Mako storage checks. They introduce no new command or deployment
coverage. Independent router loss remains open.

### Direct database calls

Commit `39e9da8dd` froze [database helpers](interface.md#direct-database-calls)
on `2d1dbec33d99dbbd`. The source gate verified 1,338 documents,
libmongoc 2.6.1 and 1,895 source bounds. Two seeds reproduced 3,213
histories. All 1,499 offline tests passed.

The `database-api` gate passed 2/2 histories and 25/25 calls on
memory Mako in 1.136 seconds, durable Mako in 1.034 seconds and
MongoDB 8.0.38 in 2.166 seconds. One program verifies a filtered
database listing around the public drop helper. The other uses
a private TLS service, checks a denied removal and verifies public
metadata before and after the authenticated account changes. It
reconnects to the administrator after clearing application users.

All 26 database header declarations now have an explicit call.
Overall, 452 of 769 publicly reachable declarations have a modeled
call or callback getter. This count leaves individual options,
failure paths and the two missing cursor symbols open.

### C client sessions and handshake descriptions

Commit `417c10fe1` froze contract `2bea4c8518e40dcf`. Two seeds
reproduced 3,222 histories, the source gate verified 1,901 source
bounds and all 1,503 offline tests passed. The public C ledger now
has calls for 34/45 declarations in the client header and 457/769
overall.

The [lifetime programs](interface.md#client-reset-and-destruction)
exercise explicit and implicit session IDs, cleanup with and without
a client reset, local failure of an invalidated handle and sending a
command to a selected server. The [description checks](interface.md#advertised-bounds-and-c-server-descriptions)
inspect the separately owned connection handshake through the public
getter on three deployment types with default and versioned clients.

| Deployment | Lifetime histories and steps | Description histories and steps |
| --- | --- | --- |
| Memory Mako | 11/11 and 62/62 | 11/11 and 261/261 |
| Durable Mako | 11/11 and 62/62 | 11/11 and 261/261 |
| MongoDB 8.0.38 | 11/11 and 62/62 | 11/11 and 261/261 |

Each suite includes its own setup. Cleanup observations establish
which IDs were sent. No server reply is exposed by the destructor.

### Legacy client database enumeration

The combined offline schedule rejected a shared disposable database
in `affde6f2e` before either program ran. Commit `dc616ec3f` reserves
one database per program on contract `90d2f45848e12d9d`. The source
gate verified 1,903 source bounds. Two seeds reproduced 3,223
histories and all 1,504 offline tests passed.

The three [direct database programs](interface.md#direct-database-calls)
passed all 33 steps on memory Mako in 1.163 seconds, durable Mako
in 1.052 seconds and MongoDB 8.0.38 in 2.140 seconds. The legacy
cursor and names helpers each observe a database before and after
its removal. The public C ledger includes 36/45 client declarations
and 459/769 overall.

### Direct client error reporting

Commit `13576efe3` froze contract `c31494508995ca3b` and `53aad2ba2`
registered the deployment suite at the command line. Two seeds
reproduced 3,233 histories. Source verification covered 1,338
documents, libmongoc 2.6.1 and 1,906 source bounds. All 1,507 offline
tests passed. The public C ledger has 37/45 client declarations and
460/769 overall.

The eight [error API programs](interface.md#error-api-selection)
passed all 28 steps on memory Mako in 0.277 seconds, durable Mako
in 0.183 seconds and MongoDB 8.0.38 in 1.028 seconds. The tests
cover a fresh client, both valid settings, unsupported versions,
repeated settings, a failed command and successful reuse.

The private peer passed the version 2 duplicate-key case. Libmongoc
2.6.1 reported the collection domain in the legacy case. This leaves
`client.legacy_write_error` under mandatory review against the
documented command domain. This separate conflict concerns a C call
on a generated response. It carries no deployment verdict.

### A single voter interrupted during commit

Commit `46dd5e049` froze twelve [single voter schedules](interface.md#interrupting-a-single-voter)
in contract `5a4ce155952c7513`. Two seeds reproduced 3,245 histories.
The source gate verified 1,906 source bounds. Each deployment has a
fresh bootstrap, takes both direct process IDs, interrupts the named
voter after dispatch and checks the continuing peer's original ID.
The losing voter must have a new ID. The final snapshot must agree
on both balances and commit with majority write concern.

The initial MongoDB source check completed all 708 public steps
but failed six shutdowns. After replacement, the data voter was
stopping ahead of the private router. Commit `6ea4726fa` keeps all
data process lifetimes beneath that router in the shutdown order.
The reruns on harness `65efd28a68723e0b` passed all 1,513 offline tests.
Durable Mako passed 24/24 histories and 708/708 steps in 0.813
seconds. MongoDB 8.0.38 passed 24/24 histories and 708/708 steps in
12.857 seconds. Both runs completed cleanup. The delays provide no
evidence of where the commit stopped.

### Commit boundaries with one surviving member

Commit `3b613ba2b` froze [the three stop points](interface.md#known-commit-boundaries-on-durable-mako)
for both-member, config-only and data-only interruptions on contract
`8570e098a4f75ed3`. All 1,515 offline tests from 259 modules passed.
Harness `6a7d18bcf2f65030` ran 18/18 schedules and passed all 1,038
public steps in 6.840 seconds. Each run used the private coordinator
`976f6de762342165` at startup and the ordinary durable process
`683b13a7d74aad47` for data and all replacements.

Four stops before a decision interrupted the coordinator and required
both original balances. Eight later coordinator interruptions required
a completed transfer. In the six data-only restarts the coordinator
remained paused while its peer reopened. Each schedule continued
through the remaining notifications and required the completed
transfer. These checks provide additional Mako durability evidence
outside ordinary deployment totals.

### Full checkpoint with a surviving voter

Commit `3b613ba2b` froze 3,245 histories on contract `8570e098a4f75ed3`
and harness `6a7d18bcf2f65030`. All three runs passed 1,515 offline
tests from 259 modules using six workers in 9.952 to 10.824 seconds.
Each target matched all ten literal examples. Times include startup
and exclude builds and offline tests. Specialist suites run separately.

| Deployment | Passed histories | Passed steps | Seconds | Additional bootstraps |
| --- | --- | --- | --- | --- |
| Memory Mako | 2,746 / 2,746 | 23,746 / 23,746 | 481.416 | 160 |
| Durable Mako | 2,867 / 2,867 | 26,154 / 26,154 | 500.753 | 201 |
| MongoDB 8.0.38 | 2,743 / 2,867 | 25,764 / 26,154 | 685.924 | 201 |

Memory excluded 80 histories and retained 68 mandatory reviews and
19 other questions. Durable Mako and MongoDB each retained 70 mandatory
reviews and 20 other questions. Neither Mako profile has a clean verdict.
The 124 failing MongoDB histories involved 62 mandatory reviews and
blocked a further 266 steps. All 124 failure locations were also open
in the preceding full source check. This freeze predates the two-shard
router handoff and the review of tokens in successful commit replies.

The C driver gate ran 138 programs in 36.483 seconds including 20.791
seconds of preparation. Libmongoc 2.6.1 passed 17/17 local programs
and 113/121 private peer programs. Three ordered batch cases, one
exhaust case, three metadata cases and the legacy insert error domain
still need review.

### Recovery through a second router

Contract `37bbd7bc11f91fba` added six libmongoc transfers with two
routers and two separate voters. The first router returns a complete
success to the relay. The relay withholds that response and denies
that client any further access to the first address. Both Mako profiles
passed 7/7 histories and 226/226 steps. The independent MongoDB 8.0.38
run passed 5/7 and 212/226. After a successful recovery on the other
router the explicit retry failed with code 251. Review of the
transaction specification and libmongoc identified a missing contract
obligation. A successful commit may supply a new recovery document.
Use the last one actually delivered, even if empty.

Contract `0f375709f10d56fb` requires the callback and public reply to
agree on the token. It checks that token on the next commit. It retains
a mandatory review of success on explicit retry after a successful
handoff. Both Mako runs initially passed 6/26 combined transfer
histories and 612/802 steps. Twenty histories lacked a token on
successful commit. Mako commit `9a4b2ee0e` derives the token from saved
transaction state. All eight selected Rust tests passed, including
checks against supplied shard names and direct-member leakage. Both
profiles then passed 26/26 and 802/802 in 14.661 and 14.987 seconds.

The independent MongoDB run passed 23/26 and 740/802. In addition to
one explicit retry failure, the relay rejected a misplaced write and
one credit matched zero documents. A fresh run passed 24/26 and
788/802. Both explicit retries after delivered automatic recovery
failed. The other failures did not recur. The setup had a separate
client seed each database and no causal dependency from the first
transaction statement on both inserts. Establish that dependency
before attributing intermittent failures to any implementation.

### Causal preconditions for a transfer

Contract `fb56a72b474ad478` connects both starting balances to the
debit through majority reads, two observed operation times and the
causal snapshot of the application session. Both Python hash seeds
produced the same 3,252 histories. All 1,521 offline tests passed.
In a fresh MongoDB 8.0.38 check both setup reads and all transaction
statements passed. The explicit retries after a successful switch
remain under review. The result was 5/7 histories and 236/250 steps.

Both Mako profiles initially passed only the setup. A member could
time out waiting for a timestamp applied by its peer. Including an
operation time also prevented the router from establishing a shared
snapshot. Commit `c073fbf5c` checks the configured peer's applied
position before writing a no-op journal entry on the lagging voter.
A client timestamp by itself cannot justify the entry. Check both
applied bounds and retain the original stable local sample test.

All 19 selected Rust tests passed. Both Mako profiles passed 7/7 and
250/250 on the focused handoff run. The combined transfer suite
passed 26/26 and 826/826 in 14.623 seconds in memory and 14.998 seconds
on durable storage. The mandatory review of `client.handoff_repeat`
still prevents a clean verdict.

### Legacy file API and malformed duplicate array keys

Commit `1b489ec19` froze `845b7620ba3324e1` with nine GridFS file
histories and 518 steps. There are 490 public C declarations with
at least one modeled call out of 769, including the 36 legacy GridFS
declarations across three headers. All 1,526 offline tests passed.
Each independent run passed 8/9 histories and 487/518 steps. Seven
creation and editing histories and the damaged-list check passed.
The C adapter could not decode a command callback on the 22nd call
of the revisions history, removal by filename.

The [pinned C implementation](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/src/mongoc/mongoc-gridfs.c#L339-L405)
initializes the array index to zero. Each projected identifier uses
that same index. The loop never increments it. The
[BSON array grammar](https://bsonspec.org/spec.html) requires
consecutive indices. Retain strict decoding of both the callback
and request. Move the multi-revision wrapper check to a private peer
with a known number of matches and a mandatory review. Exercise
the canonical projected ids and both deletion commands independently
on each deployment. A driver construction error cannot establish a
server verdict.

### Full checkpoint with causal router recovery

Commit `c073fbf5c` froze 3,252 histories on contract `fb56a72b474ad478`
and harness `69da0f20c0cbeb68`. The three runs passed 1,521 offline
tests from 260 modules using six workers in 9.543 to 10.131 seconds.
Each target matched all ten literal examples. The timings include
startup and exclude builds and offline tests.

| Deployment | Passed histories | Passed steps | Seconds | Additional bootstraps |
| --- | --- | --- | --- | --- |
| Memory Mako | 2,753 / 2,753 | 23,996 / 23,996 | 484.021 | 160 |
| Durable Mako | 2,874 / 2,874 | 26,404 / 26,404 | 504.305 | 201 |
| MongoDB 8.0.38 | 2,748 / 2,874 | 26,000 / 26,404 | 692.564 | 201 |

Memory excluded 80 histories and retained 69 mandatory reviews and
19 other questions. The durable profiles each retained 71 mandatory
reviews and 20 other questions. The independent MongoDB source check
had 126 failing histories on 63 mandatory reviews and 278 blocked steps.
The two additional failures since the preceding full source check
were the explicit retries after successful automatic recovery. No
profile has a clean verdict.

Libmongoc 2.6.1 passed 17/17 local programs and 113/121 private peer
programs in 36.493 seconds including 20.578 seconds of preparation.
Three ordered batch cases, one exhaust case, three metadata cases and
the legacy insert error domain still need review. This checkpoint
predates the legacy GridFS file programs and the duplicate key finding.

### Canonical file deletion and the private wrapper peer

Contract `f6025a26e033a343` keeps the removal of three filename
revisions on a private C peer. The peer and the command callback
decoder independently reported duplicate key `0`. The empty and
single-match cases passed, each with one handshake and seven requests.
The multi-revision call remains a failure under the mandatory rule
`client.grid_multiple_ids`.

All 1,527 offline tests passed. Memory Mako, durable Mako and MongoDB
8.0.38 independently passed 10/10 file histories and 537/537 steps
in 0.650, 0.714 and 1.374 seconds. The public wrapper with zero or
one match passed. With three matches the program checks the projection,
sends both canonical deletes and verifies counts and surviving data.
That program does not certify the multi-revision C wrapper.

### Edits to reopened files

Commit `9c9a3f20f` froze `ac6e0651cda03564` with eight single-writer
edits. All 1,530 offline tests passed. Each independent run passed
8/8 histories and 484/484 steps. Elapsed times were 0.651 seconds
in memory, 0.791 on durable storage and 1.382 on MongoDB 8.0.38.
The cases cover overwriting a partial page, spanning a page boundary,
extending at the tail and zero filling across single and multiple
pages. Each case reopened the result and checked chunk identity,
both file attributes and data, and the unrelated control record.

### Borrowed file streams and public return codes

Commit `7d2408889` froze `5e934c6537cb3260` with eight direct and
buffered stream programs and two private status checks. Both manifest
exports agreed on 3,283 histories. The offline gate passed 1,535 tests.
The full GridFS suite passed 89/89 histories and 2,335/2,335 steps
in memory in 16.014 seconds. Durable storage passed 90/90 histories
and 2,371/2,371 steps in 17.012 seconds. The MongoDB 8.0.38 run passed
90/90 histories and 2,371/2,371 steps in 21.000 seconds. Both persistent
profiles include the reopen check.

On the private peer, libmongoc 2.6.1 returned integer one for both
`mongoc_stream_flush` and `mongoc_stream_close` on a clean GridFS file.
These two obligations retain the documented zero and mandatory source
review. The separate filename removal peer still passed two cases and
rejected the three-match request and event for duplicate BSON key
`0`. The deployment coverage inventory now contains a call for 501 of
769 public declarations. A call does not certify all argument combinations.

### Errors after a successful prefix

Commit `444f831c6` froze `c8c96f48b43a27db` with five source failures,
three destination failures and four private peer cases. Both exports
agreed on 3,295 histories. All 1,539 offline tests passed. The eight
deployment cases passed 211/211 steps in memory in 0.454 seconds, on
durable storage in 0.656 seconds, and on MongoDB 8.0.38 in 1.155 seconds.
An aborted upload left its own file and chunks absent, preserved the
control file and allowed reuse of the same id. Every interrupted
download preserved the prefix and allowed a full retry.

The private peer's full-write control passed. The three short-write
checks failed. The C driver supplied 2 of 5, 256 of 257 and 258 of 513
bytes. Keep `client.grid_short_write` mandatory. These observations
exercise application callbacks in libmongoc and confer no storage credit.

### Dedicated config server with an independent data shard

Commit `0dcac0f32` froze `2b354ad05d26d764` with four conversion
schedules. The two exports agreed on 3,299 histories. All 1,543 offline
tests passed. The command inventory now requires a successful example
for 145 of 161 pages. The independent MongoDB 8.0.38 check passed
8/8 histories including bootstraps and 274/274 steps in 8.538 seconds.

Mako originally returned code 20 at the first conversion in each
schedule. Only setup passed, 2/4 histories in memory and 4/8 on
durable storage. Commit `2eeef79dd` added recipient validation,
transactional draining and remote assignment with no config shard.
A rollback test found that a streaming catalog read could not see
staged changes. Use a transactional range scan when checking that
local collections have been moved. All 11 focused Rust tests, formatting
and Clippy passed. The memory check passed 4/4 histories and 123/123
steps in 0.468 seconds. Durable storage passed 8/8 histories and
274/274 steps in 0.487 seconds, including recovery in each phase.

The implementation rejects conversion while user collections, chunks
or zone responsibilities remain locally. These checks cover conversion
with a registered recipient and an empty local data set. Live migration
of those responsibilities remains open.

### First writes with the config server dedicated

Commit `548ecfded` froze the first six ordinary checks and one restart.
On `3cdcb050e44f81d2`, Mako reported no shard for each first mutation
and omitted the data shard from the address map. Only the bootstraps
passed, 6/12 in memory and 7/14 on durable storage. The independent
MongoDB 8.0.38 run passed 12/14. The address map contained a duplicate
host key. An index build in a fresh database reported the automatic
creation flag as false.

Commit `4ace2d789` froze `d9e642afcd44c61b` with both reviews mandatory,
a raw shard reply obligation and a build on an existing collection.
On the private MongoDB deployment the explicit control passed and
the two questions remained open, 14/16 histories and 267/281 steps
in 11.886 seconds. A Mako process in the expanded baseline lost a
port race. Commit `bc28a639b` reserves the peer address during config
startup. The focused harness tests passed 32/32.

Commit `b01d683b1` added the address map and first assignment through
a verified remote connection. All 13 focused Rust tests, formatting
and Clippy passed. Mako passed 14/14 histories and 237/237 steps in
memory in 0.583 seconds, and 16/16 histories and 281/281 steps in
durable storage in 0.514 seconds. These focused runs used the adapter
before the port reservation change. They retain both mandatory
reviews. General primary selection and transactional first writes
remain open.

### Full checkpoint with config shard conversion

Commit `bc28a639b` used contract `d9e642afcd44c61b` with 3,307
locked histories and harness `0259e40cb18546e6`. Each deployment run
passed 1,548 offline tests from 266 modules in 9.670 to 11.165 seconds
using six workers. All ten literal examples matched on each profile.
The table includes deployment startup and excludes builds and offline tests.

| Deployment | Passed histories | Passed steps | Seconds | Additional bootstraps |
| --- | --- | --- | --- | --- |
| Memory Mako | 2,805 / 2,805 | 26,040 / 26,040 | 482.684 | 169 |
| Durable Mako | 2,932 / 2,932 | 28,643 / 28,643 | 505.150 | 213 |
| MongoDB 8.0.38 | 2,804 / 2,932 | 28,225 / 28,643 | 698.334 | 213 |

Memory excluded 83 histories. It retained 71 mandatory reviews and
19 other questions. Each persistent deployment retained 73 mandatory
reviews and 20 other questions. The independent MongoDB check had
128 failing histories on 65 mandatory rules and left 290 later steps
unreached. The two new failures since the previous full source check
concern the host map after conversion and automatic collection creation
during a first index build. All failures have outstanding source reviews.
None of these profiles has a clean verdict.

Libmongoc 2.6.1 passed 17/17 local programs and 116/130 private peer
programs in 37.789 seconds including 21.492 seconds of preparation.
The 14 open programs cover three ordered batches, one exhaust cursor,
three metadata cases, the legacy insert error domain, a duplicate key in
a GridFS removal array, two GridFS stream statuses and three short
destination writes. The checkpoint predates the jumbo label histories.

### Marking and clearing an indivisible range

Contract `77431eca3dda9502` at `d483370b2` added two histories for a
total of 3,309. Both hash seeds agreed. The inventory verified 1,342
source documents and libmongoc 2.6.1. The 1,551 offline tests cover
wrong owners and bounds, duplicate observations, an unmarked selector,
missing observations and the timeout. The number of command pages with
a required success is 146/161.

The initial memory check expired before a label appeared. Mako now checks
the shard key index endpoints, stops counting logical bytes at the
migration threshold and rechecks both data and shard availability before
publishing a versioned flag. The focused `jumbo` runs passed 4/4 histories
and 86/86 steps independently on memory (20.705 seconds), durable storage
(20.431) and MongoDB 8.0.38 (26.026). Three Rust placement tests passed,
including stale plans after deletion, a new distinct key, a stopped
balancer and a draining recipient. Formatting and Clippy passed.

This marking path covers a single key across an unzoned collection whose
chunks all reside on the config shard. Mixed-key collections, remote
owners, automatic migration of divisible ranges and the hashed selector
question remain open. The private catalog flag is a profile assumption.

### Stopped balancer and label recovery

Contract `cf225ac24fcbba87` froze 3,311 histories. Both runs of
`jumbo` passed all 1,552 offline tests. Durable Mako passed 8/8
histories and 184/184 steps in 20.361 seconds. MongoDB 8.0.38
independently passed 8/8 and 184/184 in 25.924 seconds. Each reopened
both members with balancing disabled, joined by the original UUID,
checked the interval before any mutation and read the payloads from
both the owner and router. The two interruptions covered marked and
cleared states. The in-memory deployment has no restart obligation.

### Server rejection during a GridFS upload

Contract `89dde8f177cd06eb` added 13 deployment histories and four
private peer programs. Both hash seeds agreed on all 3,328 histories.
All 1,555 offline tests passed. The `grid-rejection` runs passed
13/13 histories and 638/638 steps independently on memory (0.879
seconds), durable Mako (1.037) and MongoDB 8.0.38 (1.416).

A validator rejected a chosen full chunk, the short final chunk or
the file record. The stream exposed validation error 121. Each
acknowledged prefix retained its original IDs and bytes. After
explicit cleanup the same ID worked again and the control file
remained readable.

The separate `grid-reject` peer passed 1/4 programs. Rejecting the
final short chunk during close produced no extra command. After the
first, second or fourth full chunk was rejected, libmongoc 2.6.1
sent an unexpected delete. This conflicts with the GridFS operation
failure requirement and remains a mandatory client review. The
deployed convenience API cases cover only errors at close. The
direct stream cases include failures during writes.

### Published connection string checks

Snapshot `467d3ffb8dc85af9` has 3,641 histories after adding 313 local
parser cases with 1,057 public calls across 21 entry points. Fifteen
functions add local evidence beyond the existing deployment checks.
The C runner names 22 exclusions among 335 cases in 22 files. Keep the
23 reasons, including the overlapping entry, in the inventory. The new
adapter mode passes no URI to a client, resolver or server.

All 1,560 offline checks passed. A fresh `driver-model --offline --suite
uri-parser` run under libmongoc 2.6.1 passed 277 of 313 cases, including
121 expected rejections and 156 successful inputs. The other 36 remain
failures under four source reviews. The C driver rejected 23 inputs
with early value checks, four with dotted database names and five with
canonicalization strings. Four negative timeout inputs lacked a required
warning. Two inputs with possible early checks passed. Keep both outcome
and warning predicates as published. The run took 20.17 seconds, including
17.59 seconds of preparation. No endpoint run is implied by this result.

### Local URI settings

Contract `7d79621915a09636` has 3,729 histories. All 1,566 offline checks
and all 88 settings programs (881 calls to 42 APIs) passed. The
[settings model](interface.md#uri-settings-and-copies) exercises a
classification for each of 51 public option names and one negative control.
Together with the parser these programs select 47 of the 51 URI functions.
The client owner programs select the remaining four. Thirty-nine public
functions have only local evidence. Deployment coverage stays at 501 of
769 selected entry points.

A fresh `driver-model --offline --suite all` run on this snapshot under
libmongoc 2.6.1 passed 499 of 552 programs in 40.02 seconds including
20.75 seconds of preparation. The local settings and helpers passed
17 of 17, the parser 277 of 313, URI settings 88 of 88, and private
peers 117 of 134. Keep all 36 parser failures and 17 private peer
failures open. They include the previously recorded ordered inserts,
exhaust flag, metadata, legacy insert error and GridFS issues. A URI
parse or settings check never establishes deployment behavior.

### Mixed-key jumbo and imbalance checks

Contract `67126709fec29f75` adds three two-shard schedules for a total of
3,732 histories and 1,568 passing offline tests. Before the Mako change,
the lower neighbor case reached the 120-second label deadline and
the size case incorrectly reported compliance. The revised code checks
non-multikey index endpoints per interval, measures the candidate against
the collection average and rechecks the latest snapshot before applying
the label. Five focused routing tests and Clippy passed. Concurrent
inserts can invalidate a plan through either the average or the ability
to split the candidate.

Both Mako modes satisfied every applicable step in the jumbo suite.
Memory passed 10 histories with 199 steps in 20.80 seconds. Durable
passed 14 with 297 steps in 20.40 seconds. Both report a mandatory source
review. These size checks assume exactly two available shards, no zones
and all chunks owned by config. They do not establish automated migration
or detection of imbalance with data on multiple shards.

The independent 8.0 check passed 13 of 14 histories and 291 of 297
steps in 25.96 seconds. Both neighboring-key cases passed. The status
case stopped on the first required integer chunk size. The reply
contained a double. Keep `jumbo.size` mandatory alongside the existing
`placement.compliant` review. Later transitions in that history have
no 8.0 execution credit.

### Cross-shard index diagnostics and repairs

Contract `5a182a6ba33b49e0` has 3,740 locked histories. The offline
model now describes all 18 published metadata inconsistency names.
On the new [index schedules](interface.md#cross-shard-index-diagnostics),
the first memory check passed four bootstraps and stopped in all
four application histories. It omitted a missing secondary index on a
chunk owner.

Mako commit `15c0a9256` now snapshots the local catalog, releases the
storage transaction and reads the other owner's index cursor over its
verified connection. Eleven focused Rust tests and Clippy passed.
They cover getMore, numeric widths, compound key order, a missing
peer and local fixtures for an absent database and a misplaced
collection. No private deployment had its config tables edited.

Memory passed 8/8 histories and 256/256 steps in 0.59 seconds.
Durable passed 8/8 and 256/256 in 0.47 seconds. The separate MongoDB
8.0.38 run passed 8/8 and 256/256 in 4.74 seconds. Only ordinary
ascending indexes, missing copies and differences in TTL seconds
have this cross-shard execution evidence. Live diagnostics on damaged
catalogs, simultaneous catalog changes and larger clusters remain open.

### Private POSIX sockets

Contract `0cb7ae5024840f0e` contains 3,748 histories. The new
[socket programs](interface.md#private-socket-and-stream-calls)
select 27 functions including all 19 across the socket and socket
stream headers. Local programs now reach 59 functions outside the
501 exercised in deployments. All 1,585 offline tests passed.
The libmongoc 2.6.1 adapter passed 8/8 programs and 234 calls.
Twenty repetitions also passed, including immediate and expired
reads, recovery and observing EOF after consuming buffered data.
Keep `client.socket_pair` under mandatory source review because
of the positive deadline units. No local program adds deployment
coverage or resolves a URI or private peer discrepancy.

### Config drain with remaining ranges

Contract `adcc4d57c87856c8` has 3,752 histories and 1,589 offline tests.
The initial Mako check failed both new programs at drain initiation
with error 20. Mako now separates sharded and unsharded responsibilities,
validates physical identity and counts jumbo chunks only on the donor.
Seven focused Rust tests and Clippy passed.

In [these schedules](interface.md#sharded-ranges-during-config-conversion)
the application had one or three chunks before the drain. Memory passed
4/4 histories and 111/111 steps in 0.49 seconds. Durable passed 8/8
and 236/236 in 0.53 seconds. MongoDB 8.0.38 independently passed 6/8
and 234/236 in 8.30 seconds. Its two final status replies carried the
expected reason but a double chunk size. Keep the documented integer
requirement under `dedicated.range_size` review. The three-chunk
programs end with the balancer stopped. The one-chunk programs drop
the disposable collection before moving the primary. Automatic range
migration is still open.

### Unsharded collections and the cleanup window

The [populated conversion programs](interface.md#draining-unsharded-collections-from-config)
first exposed an error 20 at drain initiation on Mako. Commit `1f22f6c03`
adds manual collection work lists and verifies the name, owner and UUID
of each earlier move before changing the primary. On contract
`21931a4fca49d251`, memory passed 4/4 histories and 106/106 steps
in 300.43 seconds. Durable passed 8/8 and 229/229 in 300.47 seconds.
The application remained readable on the new primary after conversion,
an update and restoration of the config shard.

Two independent 8.0 checks stopped after the collection moves. The
first lacked the published `pendingDataCleanup` state. The next
recognized the state but expired after 30 seconds. The pinned
[deletion parameter](https://www.mongodb.com/docs/v8.0/reference/parameters/#mongodb-parameter-param.orphanCleanupDelaySecs)
specifies a 900-second default. Commit `0428ae083` grants 1,020
seconds from the first completion probe only after a valid cleanup
response. Repeated polls cannot reset the clock. The run on contract
`5a182a6ba33b49e0` passed 8/8 histories and 229/229 steps in
1,236.71 seconds with MongoDB 8.0.38. An outstanding cleanup never
satisfies completion.

### Full checkpoint with paired index diagnostics

Commit `15c0a9256` used contract `5a182a6ba33b49e0` with 3,740
locked histories and harness `aeb4aa66d76f3c33`. Each deployment
passed 1,581 offline tests from 272 modules in 10.46 to 11.30
seconds on six workers. All ten literal examples matched per target.
The table includes deployment startup and excludes builds and offline tests.

| Deployment | Passed histories | Passed steps | Seconds | Additional bootstraps |
| --- | --- | --- | --- | --- |
| Memory Mako | 2,840 / 2,840 | 27,239 / 27,239 | 486.796 | 180 |
| Durable Mako | 2,975 / 2,975 | 30,063 / 30,063 | 600.771 | 228 |
| MongoDB 8.0.38 | 2,844 / 2,975 | 29,635 / 30,063 | 1,570.894 | 228 |

Memory excluded 87 histories and retained 72 mandatory and 19
additional reviews. The persistent profiles retained 74 mandatory
and 20 additional reviews. Every one of the 131 failures on MongoDB
intersects one of 67 mandatory rules. Another 297 steps were not
reached. The three additional failures since the previous full source
run concern a lock mode, a recovered commit counter and the type of
the jumbo threshold size. Keep the source questions open even when
timing changes a later result.

Libmongoc 2.6.1 passed 499/552 programs in 42.39 seconds including
22.40 seconds of preparation. Local helpers passed 17/17, URI parsing
277/313, URI settings 88/88 and private peers 117/134.
The [source reviews](coverage.md#published-assertions) and all 53
open C programs still block a clean compatibility claim.

### Overlapping long waits in Mako

On commit `2594d30e3`, contract `adcc4d57c87856c8` and harness
`60be23b5a353310b`, the full memory run passed 2,844 histories and
27,350 steps in 300.585 seconds. Durable passed 2,983 histories and
30,299 steps in 315.927 seconds. Both passed 1,590 offline tests and
the ten literal examples. Memory retained 73 mandatory and 19
additional reviews. Durable retained 75 mandatory and 20 additional
reviews.

The earlier durable schedule needed two waves for eight five-minute
waits. The new schedule can overlap all eight and run background
expiration checks in isolated processes. The MongoDB deployment
retains six workers and starts the long cleanup paths first. The two
snapshots also differ in coverage. The timings describe these runs only.

### Full checkpoint with automatic range migration

Commit `d8fdbbf3e` used contract `b732ed5e54d72d09` and harness
`c5ccb96ca8f3c693`. The manifest contains 3,755 histories. Each run
passed all 1,594 offline tests across 275 modules in 10.48 to 11.54
seconds on six workers. All ten literal examples matched on each target.
The table includes deployment startup and excludes builds and offline tests.

| Deployment | Passed histories | Passed steps | Seconds | Additional bootstraps |
| --- | --- | --- | --- | --- |
| Memory Mako | 2,848 / 2,848 | 27,461 / 27,461 | 300.595 | 184 |
| Durable Mako | 2,989 / 2,989 | 30,468 / 30,468 | 320.210 | 235 |
| MongoDB 8.0.38 | 2,857 / 2,989 | 30,033 / 30,468 | 1,249.685 | 235 |

Memory excluded 90 histories and kept 73 mandatory and 19 additional
reviews. Persistent profiles kept 75 mandatory and 20 additional
reviews. Of the 132 failed histories in the MongoDB audit, 131
intersect 67 mandatory rules. The remaining failure stopped after
1,020 seconds waiting for conversion of the config shard. This also
happened in the focused audit, which passed 5/6 histories and 160/169
steps. The [cleanup parameter](https://www.mongodb.com/docs/v8.0/reference/parameters/#mongodb-parameter-param.orphanCleanupDelaySecs)
is a minimum. The test budget gives no guarantee about the actual
time required. Keep the completion requirement and timeout open.
Another 303 steps were not reached in the full run.

Libmongoc 2.6.1 passed 507/560 programs in 44.38 seconds including
24.21 seconds of preparation. Local helpers passed 17/17, URI parsing
277/313, URI settings 88/88, sockets 8/8 and private peers 117/134.
The separate commit interruption check passed 18/18 schedules in 6.75
seconds. Source reviews and the 53 unresolved C programs remain open.

### Evacuating one range with its UUID and indexes

The first memory check stopped after 120 seconds waiting for the
application range to move. With commit `d8fdbbf3e` the focused checks
passed 111/111 steps in memory and 169/169 on durable storage.
The donor offers the bounded collection to its startup-approved peer.
The recipient verifies the image with the live donor, writes the records
under the original UUID and flushes before acknowledging. The donor
rechecks the data and placements in the transaction that publishes
ownership. Conflicts preserve the donor. Changed copies after a lost
acknowledgement can require intervention.

Contract `584b8476f5ed3ec3` added two schedules for ready indexes.
The indexed move initially reached the 120-second limit. With commit
`4756e3fcd`, 26 focused Rust tests and 1,596 offline tests passed.
The migration suite passed 6/6 histories and 172/172 steps in memory
and 10/10 histories and 298/298 steps on durable storage. These runs
still used immediate physical cleanup. The next snapshot changes that
timing. Limits include one ordinary collection with one ascending
identifier range, 256 records, 4 MiB of encoded rows and definitions,
no overlapping application writes and a vacant recipient.

### Donor deletion timing

Contract `32d4e6788c65147a` added the short delay schedule. Memory
initially failed on the parameter read. Commit `a115ff4df` captures
the configured deadline and physical tree ids in the ownership change.
The background worker reclaims them in batches. A restart test covers
the waiting and reclaiming phases and reuse of the old namespace.

All 1,598 offline checks, 31 focused Rust tests and the package lint
check passed. The focused short delay case and its bootstrap passed
70/70 steps in 25.508 seconds in memory, 25.344 seconds on durable
storage and 29.069 seconds on MongoDB. These results apply only to
the configured schedule. The full default delay audit remains separate.

### Full checkpoint with delayed range deletion

With commit `a115ff4df`, contract `32d4e6788c65147a` and harness
`19672cd9794f896e`, the manifest contains 3,758 histories. The six
offline workers passed 1,598 checks across 275 modules in 11.11 to
11.52 seconds. Each endpoint passed all ten literal examples. Times
include deployment startup and exclude compilation and offline checks.

| Deployment | Passed histories | Passed steps | Seconds | Additional bootstraps |
| --- | --- | --- | --- | --- |
| Memory Mako | 2,852 / 2,852 | 27,592 / 27,592 | 911.357 | 186 |
| Durable Mako | 2,995 / 2,995 | 30,667 / 30,667 | 911.016 | 238 |
| MongoDB 8.0.38 | 2,863 / 2,995 | 30,232 / 30,667 | 1,260.355 | 238 |

Memory excluded 91 histories and kept 73 mandatory and 19 additional
reviews open. Both persistent profiles kept 75 mandatory and 20
additional reviews. In the MongoDB audit 131 failures intersected 67
mandatory rules. Another 303 steps were not reached. The remaining
timeout occurred at step 34 of `dedicated_auto_complete`. At 1,020
seconds the donor still reported a pending deletion and no nonempty
collection. The earlier focused run on `584b8476f5ed3ec3` also stopped
there, with 9/10 histories and 289/298 steps in 1,033.476 seconds.
The 900-second minimum now accounts for most of both Mako runs.

Libmongoc 2.6.1 passed 507/560 programs in 44.734 seconds, including
24.981 seconds of preparation. Local helpers passed 17/17, URI parsing
277/313, URI settings 88/88, sockets 8/8 and private peers 117/134.

### Successive blocking moves

Contract `d836301a4402e372` moves a second and third range onto a
populated owner. It checks physical UUIDs, data and indexes after each
move, including a missing recipient index, repair and retry, and restart.
The initial Mako checks passed 4/8 histories in memory and 5/10 on disk.
Commit `bde411b2d` preserved identity across the first interior move
and checked previous ranges before extending the recipient. The focused
runs passed 8/8 histories and 351/351 steps in memory, 10/10 and 464/464
on durable storage and 10/10 and 464/464 on MongoDB. The implementation
still requires a startup-approved pair, an ascending integer identifier,
a bounded image and no concurrent writes during migration.

All 1,602 offline checks, 40 focused Rust tests, package lint and 18/18
commit interruption schedules passed. The fast suite passed 2,796/2,796
histories and 27,269/27,269 steps in 256.902 seconds in memory and 273.482
seconds with durable storage. Each used 165 additional bootstraps and left
73 mandatory and 17 additional reviews open.

### Full checkpoint with shard distribution

Commit `99da3a442` ran contract `fb89e086d164cdcb` with 3,769 histories
and harness `f56bf1327d9e63d2`. The six offline workers passed 1,609 checks
across 277 modules in 9.89 to 12.36 seconds. All three deployments passed
the ten literal examples. The table includes startup and excludes compilation
and offline checks.

| Deployment | Passed histories | Passed steps | Seconds | Additional bootstraps |
| --- | --- | --- | --- | --- |
| Memory Mako | 2,872 / 2,872 | 28,232 / 28,232 | 910.793 | 196 |
| Durable Mako | 3,017 / 3,017 | 31,420 / 31,420 | 910.593 | 249 |
| MongoDB 8.0.38 | 2,882 / 3,017 | 30,944 / 31,420 | 1,305.505 | 249 |

Memory excluded 92 histories and kept 74 mandatory and 19 additional
reviews open. The persistent deployments each kept 76 mandatory and 20
additional reviews. MongoDB had 135 failures spanning 69 mandatory rules
and 341 unreached steps. The three variable-width distribution cases
remain open. The primary sync source did not converge within 30 seconds.
Both default-delay cleanup cases passed, including all 60 steps of an
independent focused run in 1,203.991 seconds. The budget now allows two
sequential deletion queues on a populated config shard.

Libmongoc 2.6.1 passed 507/560 programs in 38.032 seconds, including
17.533 seconds of preparation. Local helpers passed 17/17, URI parsing
277/313, URI settings 88/88, sockets 8/8 and private peers 117/134.
All 18 commit interruption schedules passed in 7.043 seconds.

### Measuring shard distribution

Commits `55fba82fe` and `2579bd9bf` added three
variable-width cases and three equal-width controls. Each Mako deployment
initially passed 6/12 histories and 213/289 steps. Commit `99da3a442`
measures live BSON on each approved member and retained records on the
donor. It checks identity and placement around the remote read, without
a distributed atomic snapshot. Both Mako runs passed 12/12 histories and
289/289 steps. The 44 focused Rust tests and package lint passed.
MongoDB passed 9/12 and 241/289. The published size definition still
needs review for unequal document lengths.

### Split collections and pools

Contract `b82b371ce659640b` added 12 pool programs covering admission,
copied declarations and borrower settings. Each deployment passed all 189
steps. Contract `81093d73db520ca9` added automatic evacuation of split
collections, including indexed, timed deletion and restart cases. The
first indexed Mako run stopped at step 58. Commit `35f5adc37` moves one
interval per round, preserves earlier recipient ranges and retains each
donor range separately until reclamation. The 46 focused Rust tests and
package lint passed. Memory passed 10/10 histories and 579/579 steps.
Durable storage and MongoDB each passed 12/12 and 708/708. The scope is
still one approved pair, ascending integer keys, at most 256 records and
intervals, 4 MiB and no concurrent writes during migration.

### Driver streams and fast runs

On `81093d73db520ca9`, commit `d60c04711` overlapped independent
deployments while preserving the order and lifetime of every group.
The memory fast suite fell from 256.709 to 148.645 seconds. Durable
storage finished in 156.461 seconds. Each passed all 2,830 histories,
28,326 steps and ten published examples. These runs omit the long
default-delay checks. The reports retain the 20 slowest histories
without request or reply contents.

Contract `4d1c8c0088f5566c` added eight private OpenSSL programs.
All 286 TLS steps and 234 raw socket steps passed with libmongoc
2.6.1. The accept and connect timeout unit remains under source
review. These cases count only toward local driver coverage.
The offline run passed 1,624 checks.

### Full checkpoint with manual range retention

Commit `9d0df0b88` ran contract `175a90f1ab9d2536` with 3,814 histories
and harness `8b044aa8fa87a7e5`. Six offline workers passed 1,634 checks
in 282 modules in 11.726 to 12.797 seconds. All three deployments passed
the ten exact examples. Timing includes startup and excludes offline
checks and compilation.

| Deployment | Passed histories | Passed steps | Seconds | Additional bootstraps |
| --- | --- | --- | --- | --- |
| Memory Mako | 2,924 / 2,924 | 30,168 / 30,168 | 910.873 | 213 |
| Durable Mako | 3,073 / 3,073 | 33,630 / 33,630 | 910.932 | 268 |
| MongoDB 8.0.38 | 2,939 / 3,073 | 33,156 / 33,630 | 1,348.037 | 268 |

Memory excluded 94 histories and kept 74 mandatory and 19 additional
reviews open. Each persistent target kept 76 mandatory and 20 additional
reviews. The MongoDB audit failed 134 histories under 68 mandatory
rules and did not reach a further 340 steps. The primary sync source
converged in this run. Its earlier timing failure remains under review.
Each deployment was checked against the frozen contract independently.

Libmongoc 2.6.1 passed 516/569 programs in 41.370 seconds, with one
20.013 second preparation. Local helpers passed 18/18, URI parsing
277/313, URI settings 88/88, sockets 8/8, TLS 8/8 and private peers
117/134. All 18 commit interruption schedules passed in 7.121 seconds.

### Private certificates and migration controls

Commit `7175f9c04` added six TLS override programs on top of the earlier
X.509 logins. Each deployment passed all 12 histories and 87 steps on
`dfb6f70aae7a0362`. The client and pool setters now have direct
witnesses. Deployment programs cover 511 of 769 public declarations.

On `5488c923df39d084`, memory passed 8/8 histories and 468/468 steps for
paused migrations. Durable storage and MongoDB passed 10/10 histories
and 613/613 steps including restart. Each pause lasted through at least
one observed balancer round before any release.

On `175a90f1ab9d2536`, both Mako backends initially passed 9/16
manual cleanup histories and 443/648 steps. The first retention fix
reached 14/16 and exposed a cleanup check that rejected shared
ownership. Commit `9d0df0b88` validates mixed ownership, stores the
individual deletion deadline at publication and preserves earlier
tasks through a subsequent blocking move. Memory passed 16/16 and
648/648 in 15.509 seconds, durable storage in 15.495 seconds and
MongoDB in 25.193 seconds. All 34 focused Rust tests and lint passed.
Successive blocking move checks still passed 8/8 in memory and 10/10
on disk.

### Migration permission and driver observations

Contract `cc75f0f2920089f9` added ten manual admission histories with
1,637 offline checks across the full contract. Before the permission fix,
memory passed 13/18 histories and 379/461 steps. Durable storage passed
14/20 and 447/544. Commit `0619b4dd8` checks permission before copying
and again at publication. All 35 focused Rust tests and lint passed.
Memory passed 18/18 and 461/461 in 0.566 seconds. Durable storage passed
20/20 and 544/544 in 0.681 seconds. MongoDB passed 18/20 and 526/544
in 12.775 seconds. Both explicit false throttle cases with a write
concern succeeded. The [documented condition](https://www.mongodb.com/docs/v8.0/reference/command/moveChunk/)
remains required and under review in `9de9df37225a4ebf`.

Contract `ef19e2ad00ed6771` checked a 100 ms read timeout against an
awaitable 700 ms hello, explicit restoration and checkout of the same
borrower. All deployments passed 4/4 histories and 34/34 steps.
Contract `a437f16cc6b16e26` checked exact C error-label lookups on
interrupted statements. Each deployment passed 3/3 and 48/48.

Contract `99b6f1d8056d22df` contains 3,831 histories and 1,646 offline
tests. Deployment plans exercise 519 of 769 public C declarations. The
six topology description calls now have checks spanning two retained
descriptions and their release. Memory passed 3/3 histories and 28/28
steps in 0.690 seconds. Durable storage and MongoDB each passed 5/5 and
45/45, including discovery of three voters, in 2.486 and 26.660 seconds
respectively.

### First indexed moveRange

Contract `00696d7716f6f921` added six histories at commit `acc702def`.
With an indexed donor and a fresh recipient, the first move returned
code 115 on both Mako backends. Memory passed 5/10 histories and
185/383 steps. Durable storage passed 6/12 and 222/491. The focused
storage test reproduced the admission failure.

Commit `8dbac5c50` carries supported ready indexes in the range copy.
A change of definitions before publication invalidates the plan. All
36 focused Rust tests and lint passed. Memory passed 10/10 and 383/383
in 0.587 seconds. Durable storage passed 12/12 and 491/491 including
restart in 0.776 seconds. The MongoDB audit passed 12/12 and 491/491 in
8.432 seconds. The separate blocking moveChunk checks still passed
8/8 histories and 351/351 steps in memory and 10/10 and 464/464 on
disk. The offline checks passed 1,649 tests. The history lock now
covers 3,837 histories.

### Router index builds

Commit `a18b4e361` froze contract `c0218837e1bffbbd` with 3,844 histories
and 1,653 passing offline tests. The first build was rejected by both
Mako backends. Memory passed 6/12 histories and 226/309 steps. Durable
storage passed 7/14 and 265/375. Commit `d777b23ae` verifies the paired
collection, builds ordinary indexes and keeps a result for each owner.
The local build can persist if the peer fails. This covers quiescent
nonunique builds, listing and idempotent repair.

All 48 focused Rust tests and lint passed. Memory passed 12/12 and
309/309 in 0.495 seconds. Durable storage passed 14/14 and 375/375 in
0.554 seconds. The MongoDB audit passed 14/14 and 375/375 in 8.454
seconds. Both Mako backends still passed the cross-shard consistency
diagnostics with 8/8 histories and 256/256 steps.

### Full checkpoint with paired index builds and removal

Commit `066b15936` ran 3,862 histories under contract
`84e1d185c38c4487` with harness `ceefb337ea13deb4`. Six workers passed
1,657 offline checks in 288 modules in 11.535 to 11.991 seconds.
All deployments matched the ten exact example assertions. Each row
comes from an independent run. Times include deployment startup and
exclude offline checks and compilation.

| Deployment | Passed histories | Passed steps | Seconds | Additional bootstraps |
| --- | --- | --- | --- | --- |
| Memory Mako | 2,996 / 2,996 | 31,911 / 31,911 | 910.644 | 242 |
| Durable Mako | 3,154 / 3,154 | 35,705 / 35,705 | 911.211 | 301 |
| MongoDB 8.0.38 | 3,015 / 3,154 | 35,197 / 35,705 | 1,376.415 | 301 |

Memory excluded 99 histories and retained 76 mandatory and 19 other
reviews. Each persistent profile retained 78 mandatory and 20 other
reviews. The MongoDB audit failed 139 histories involving 70 mandatory
rules and left 369 subsequent steps unreached. The additional failures
since its last full run involved explicit throttle settings, index name
arrays starting with an asterisk and a lock report. All remain open.

Libmongoc 2.6.1 passed 516/569 programs in 38.617 seconds with one
17.382 second preparation. Local helpers passed 18/18, URI parsing
277/313, URI settings 88/88, sockets 8/8, TLS 8/8 and private peers
117/134. All 18 commit interruption schedules passed in 7.083 seconds.

### Index selections on one or two owners

Commit `69f4bc8a6` specified removal by name, pattern, array and
wildcard, plus protection of the identifier and missing-name failures.
On `39a11d61035afd16`, memory passed 19/26 histories and 465/528
steps. Durable storage passed 20/28 and 509/594. The MongoDB audit
passed 26/28 and 580/594. Two lists beginning with an asterisk
succeeded despite containing an absent name. Commit `ce54f34a2`
marked `catalog.drop_star_array` for mandatory review. The requirement
for rejection and preservation stays unchanged.

Commit `066b15936` verifies the peer identity and matching physical
definitions before changing a paired catalog. A scalar wildcard selects
every ready secondary. Lists resolve as names before ready index removal.
All 50 focused Rust tests and lint passed. Memory passed 26/26 histories
and 528/528 steps in 0.509 seconds. Durable storage passed 28/28 and
594/594 in 0.600 seconds. An interruption between the two member commits,
conflicting catalogs and in-progress builds need separate checks.

### Direct discovery and a single missing index

Commit `e63cbd523` froze `2dc065f389658d91` for four direct discovery
histories. Each deployment passed 4/4 and 64/64 steps. Registration,
heartbeat, topology, server and destruction checks bring the deployment
inventory to 543 of 769 public functions, including all 79 in
`mongoc-apm.h`. The interrupted handshake checks driver behavior at
a relay before command delivery.

Commit `183b91268` specified removal of an ordinary or expiry index
present on one populated owner. Contract `d20786f2542b3799` added
read-only diagnostics after explicit rejection and kept the original
success predicate under mandatory review. MongoDB 8.0.38 passed 8/16
histories and 372/482 steps in 13.732 seconds. Each of the eight
rejections had four matching catalog diagnostics. They earn no credit.
The [cleanup recommendation](https://www.mongodb.com/docs/v8.0/core/index-creation/#sharded-collections)
does not resolve the router status for an absent definition.

Before the implementation change, memory passed 6/12 histories and
264/330 steps, durable storage 8/16 and 372/482. Commit `3ce0367e5`
limits single-owner removal to a verified name or unambiguous key
when every other definition agrees. It passed 52 focused Rust tests
and lint. Memory passed 12/12 histories and 330/330 steps in 0.573
seconds. Durable storage passed 16/16 and 482/482 in 0.712 seconds.
The existing removal suite still passed 26/26 and 28/28 respectively.
The combined status remains under review.

### Index commands with an owner offline

Commit `045e77e31` froze contract `26d478cd3615d126`. Each deployment
passed 1,669 offline checks. Memory passed 4/4 histories and 96/96
steps in 0.386 seconds for routed builds and drops after stopping the
second member. Durable storage passed 8/8 and 223/223 in 0.518 seconds,
MongoDB 8.0.38 passed 8/8 and 223/223 in 21.017 seconds. The persistent
cases reopened the same voter, checked the flushed catalog before
repair, restored any missing definition and verified placement and
all rows. The surviving owner's targeted index could be present or
absent. The unrelated index was required throughout. A stop after
dispatch is outside this schedule.

### Cursor batches during owner loss

Commit `0bcb267c5` froze contract `8c4a1d149751b0cf` with 3,887
histories. The MongoDB 8.0.38 audit passed 18/18 histories and 397/397
steps in 25.052 seconds. A complete continuation from a buffered merge
is permitted. Otherwise an allowed subset needs the full available
suffix, a prefix of the missing owner's rows and the partial marker.

Before the fix, memory passed 14/16 histories and 340/346 steps.
Durable storage passed 15/18 and 381/397. The first continuation
lacked the partial marker when the merge began during an outage.
Commit `1a2686bbe` keeps the marker with the merge. Memory passed
16/16 and 346/346 in 0.399 seconds. Durable storage passed 18/18 and
397/397 in 0.419 seconds, including the fresh query after recovery.
The package lint passed.

An overly broad Rust filter selected a historical replay test. The
run was interrupted and discarded. The 18 focused tests passed
separately. The new `units` command verified 70 exact names before
running 70/70 tests in 2.59 seconds after compilation. Its list
contributes to the harness digest. These Rust checks provide no
interface verdict. The offline gate passed 1,675 checks.

### A missing owner before C cursor iteration

Commit `ae89d66dd` specified three libmongoc schedules. The first
run stopped at the direct flush in all three. A standalone command
helper incorrectly prohibited a read preference on a direct replica
connection. Commit `9d9a33ffb` applied the [single topology rule](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/server-selection/server-selection.md#L794-L810)
and the pinned C command assembly rules. The caller supplies a bare
command and the monitor must observe the driver's preference.

On `4fb7ad8cb038ad79`, all 1,681 offline tests passed. The six
histories including bootstraps passed all 101 steps per deployment.
Memory took 0.290 seconds, durable storage 0.283 and the independent
MongoDB 8.0.38 audit 19.153. The three programs cover omission,
explicit denial and permission for partial results. Only the last
permits iteration through both marked batches.

### A missing owner between C calls

Commit `51627ec3a` froze `63f7a7ed12ad1001` with 3,893 histories.
The three new schedules issue one call at a time on a live cursor.
They require a healthy first reply, the same public ID and the new
batch size before interrupting the second owner. Each continuation
requires a single consistent outcome for the monitored reply, rows
and cursor status. No particular amount of buffering is assumed.

All 1,685 offline checks passed. With both interruption points the
C suite passed 12/12 histories including bootstraps and 203/203 steps
per deployment. Memory took 0.381 seconds, durable storage 0.338 and
the independent MongoDB 8.0.38 audit 19.359. These schedules do not
force every legal continuation. The offline counterexamples check
the distinction between buffered, partial and rejected replies.

### Faster offline iteration

Commits `7f0a78183` and `2f0d8e6fc` retain full verification before
a deployment and let `check --module` select a diagnostic subset by
exact name. Under `63f7a7ed12ad1001`, digest verification for all
3,893 histories after compilation took 3.097 seconds in a sample run.
The previous sample took 7.119 seconds. Four router option tests
completed in 1.478 seconds including Python startup. The two cursor
outage modules passed 13 tests in 12.158 seconds including startup.
Tests that use the whole registry still incur compilation time.

The parallel C adapter build produced the same 350,744 bytes as the
serial compiler invocation. The paired local timings were 0.753 and
2.485 seconds. With this build path, 1,690 offline tests passed in
9.604 seconds using six workers and 58.102 seconds serially. Separate
preparation took 10.810 and 11.147 seconds. These timings exclude
container startup and vary with host load.

### Library lifetime and loaded release

Commit `5e4750313` froze `332be7247b4365ed` with 3,894 histories.
The separate runtime program passed all 13 calls on libmongoc 2.6.1.
The compiled adapter rejected five invalid schedules including missing
or repeated initialization and cleanup, and a query after cleanup.
The local inventory now selects 71 functions in addition to the 543
selected by deployments. These are function witnesses only.

The six offline workers passed 1,693 tests on each target. All three
reports recorded the release history digest `8a7da84131b2a944`
separately from deployment history digests. Memory passed 12/12 cursor
outage histories and 203/203 steps in 0.393 seconds, durable storage
in 0.369 and the MongoDB 8.0.38 audit in 19.264. The driver audit passed
517/570 programs in 32.699 seconds with one preparation of 11.863.
The 36 parser and 17 private peer failures remain open.

### Private logging configuration

Commit `f76ecb408` froze `04eb770d7eb64168` with 3,903 histories.
The nine logging programs passed all 208 calls on libmongoc 2.6.1.
They include failed lookups and invalid setting combinations. Each
reload checks its own return value as well as the subsequent getters.
The local inventory now selects 75 additional public functions.

All 1,696 offline tests passed. The driver audit passed 526/579
programs in 32.906 seconds with 12.135 seconds of shared preparation.
The 36 URI and 17 private peer failures remain open. The runtime
history now uses the general lifetime clause shared with logging.
Its new digest begins `f7403a898f1b4a98`. Memory verified the new
preflight before passing 12/12 cursor outage histories and 203/203
steps in 0.395 seconds.

### Full checkpoint with paired indexes and shard outages

Commit `51627ec3a` froze 3,893 histories under contract
`63f7a7ed12ad1001` with harness `128e2a422e3cc89d`. The six offline
workers passed all 1,685 tests in 294 modules in 11.883 to 13.523
seconds. Each deployment passed ten exact published example checks.
The three runs were independent. Times cover deployment startup and
execution, excluding offline checks and compilation.

| Deployment | Passed histories | Passed steps | Seconds | Additional bootstraps |
| --- | --- | --- | --- | --- |
| Memory Mako | 3,044 / 3,044 | 32,950 / 32,950 | 911.370 | 264 |
| Durable Mako | 3,212 / 3,212 | 37,074 / 37,074 | 910.935 | 328 |
| MongoDB 8.0.38 | 3,066 / 3,212 | 36,458 / 37,074 | 1,413.161 | 328 |

Memory excluded 104 histories. It retains 77 mandatory and 19 other
rules under review. Each persistent profile retains 79 mandatory
and 20 other rules under review. No histories were blocked.

The MongoDB audit failed 146 histories involving 71 mandatory rules
and left 470 later steps unreached. Eight new failures concern the
success reply for removing a partially installed index. All 32
catalog diagnostics passed without verdict credit. A previously
failing lock report passed this time. The timing question remains
open. Every failure had a named review obligation.

The C driver check passed 516/569 programs in 41.739 seconds with one
preparation of 20.193 seconds. The separate durable coordinator check
passed all 18 commit interruption schedules in 7.109 seconds.

### Checks after the full checkpoint

Contract `04eb770d7eb64168` retains every digest above and adds ten
local C driver histories. Its harness includes the release preflight
and offline preparation improvements. The [driver audit](#private-logging-configuration)
covers the additional histories. The seven deployment command logging
programs passed 145/145 steps on each target. Each recorded the
independent runtime check. Execution took 0.272 seconds in memory,
0.183 on durable storage and 1.013 on MongoDB 8.0.38.

The serial offline gate passed 1,696 tests in 58.772 seconds after
11.196 seconds of preparation. The reviewed Rust list passed 70/70
in 2.70 seconds after compilation. Fresh exports reproduced both the
3,903 history digests and the coverage matrix.

The fast memory run passed 2,980/2,980 histories, 32,276/32,276 steps
and 10/10 exact examples in 150.890 seconds. Preparation took 10.227
seconds and the six offline workers took 8.546 seconds. This run
excludes the [long schedules](../../../docs/architecture/mongodb-8-roadmap.md#working-cadence)
and still reports pending source review.

### Release-pinned shard key command

Contract `a42d18d501b040e3` has 3,923 frozen programs. The
`shard-analysis-command` selection passed 21 scheduled histories and
87 steps on MongoDB 8.0.38. It includes replica initialization, 19
raw programs and one libmongoc program. The [formal model](interface.md#candidate-shard-key-measurements)
keeps all ten shell histories independent. The offline gate passed
1,703 tests. Two hash seeds produced the same complete manifest.
The source extraction rechecked 1,357 locked inputs plus libmongoc
2.6.1. Only declarative IDL and published tests from the pinned MongoDB
release supplement the current documentation and driver authorities.
No raw command page remains without a witness. Rejection-only commands,
remaining option semantics and the source reviews still need work.

On initial contract `04eb770d7eb64168` the adapter now retains the
actual interrupted statement's reply for adjacent public label lookups
both through the relay and with server-controlled connection loss.
The rerun reached all 273 server fault histories, including 79 that
had been blocked. One expected failpoint entry count remained in
dispute. A separate elapsed-interval failure passed on rerun. Retain
the timing issue for investigation.

### Reference-only tests for retries, elections and range size

On `bbb162a6d70a2f3b` the observer passed all 67 helper histories and
769 steps. Before following the unified cluster time prerequisite, 3 of
12 separate two-router trials failed at the first insert with code 272.
After the fix all 12 repeat trials passed. Trials supply no extra coverage.
On `6f95a8b3695e4968` the 24 pool fault histories passed all 195 steps.

On `7c46b211d700cdca` the server fault suite passed 273 histories and
2,387 steps. The primary change suite passed four histories and 44 steps.
The targeted voter handoff and pool election runs passed 29 and nine
steps including setup. Maintenance passed 11 of 12 histories. Repeating
identical active options returned success against the blocking rule.

On `218b94b8cef3c55f` the 1,729 offline tests passed. Placement, cluster
catalog, jumbo and dedicated range checks passed all 59 histories and
801 steps. The 19 separate integer checks disagreed with the numeric
representations in MongoDB. The three index rollback hypotheses also
failed. These discrepancies retain a nonzero process status. The decision
ledger now classifies 15 of the 117 initial questions.

### MongoDB-only checkpoint and follow-up

The 35-report audit of `05c62b53c146d28f` accounts for 3,928 distinct
histories. The default MongoDB selection passed 3,091 of 3,237 scheduled
histories including 328 repeated prerequisites. Of 37,194 steps, 36,578
passed, 146 failed and 470 remained unchecked after a failure. None were
blocked. Independent comparisons matched six of 43 open source questions,
zero of four published Stable API expectations and all ten published
examples. In separate profiles, server fault checks passed 272 of 273
histories and driver helper checks passed 66 of 67. The other five
control and observer suites passed. The 27 private C selections passed
526 of 579 programs. These numbers describe that audit only.

After correcting the control and observer schedules, fresh runs passed
273 of 273 server fault and 67 of 67 driver helper histories. Focused
catalog transaction checks passed 49 histories and 511 steps. Two of
12 independent published expectations matched. Owner index cleanup
passed 16 histories and 522 steps. None of eight additional predictions
of overall success matched the mixed owner replies. The map and
first-create checks passed 28 histories and 341 steps, with independent
failures for duplicate map keys and a first-create flag.

On `48e9242610ee2ee5` the output, view, query analyzer and sampled-query
selections passed 41, 10, 20 and three histories respectively. On
`21b4b1690bec9893` all 1,735 offline tests passed. The oplog selection
passed 22 scheduled histories and 111 steps twice, including three
orderly restarts. In each run one of two additional persistence checks
after forced interruption failed. The [ledger](reviews.json) records
31 of the original 117 decisions at this checkpoint.

### MongoDB 8.0.38 expression, calendar and capacity review

The five string and conversion suites passed 141 histories and 522
steps, with 25 independent published expectations failing. Numeric,
object and window checks passed 47 histories, with 15 discrepancies.
Sampling passed ten of 11. The fractional-size requirement failed and
the separate prediction for zero disagreed with the release. Window
tests exercise both an explicit classic plan and an eligible slot-based
plan. The classic run failed the double-zero requirement. The gap
suite passed 23 of 27 histories, with four duplicate coordinate
failures. The quantile suite passed 11 of 16. The maximum for zero
and all-negative data still violates the specified endpoints.

Direct calls to the pinned libbson library passed all six time programs
and 53 calls. Nine of 34 date arithmetic histories and five of 20 calendar
histories failed, including unsigned ObjectId seconds and pre-epoch
values. Both default rejection and explicit enablement of rank fusion
passed across 21 histories and 87 steps.

On `a488b8a2a51cc2da` the 4,077 histories regenerated identically under
two hash seeds. The depth parameter and reserve are extracted independently
from pinned declarations. The release passed 33 capacity histories and
140 steps at default and two constrained limits. All 20 additional
predictions based on the manual's 100-level limit disagreed at the
default setting. The [ledger](reviews.json) has decisions for 61 of the
117 initial questions. A decision can retain a failing requirement.

### Frozen MongoDB validation and scoped follow-ups

Commit `a70c223fa` freezes contract `a488b8a2a51cc2da`. All 1,749 offline
tests passed. The reference reporter reconciled 37 independent reports
against 4,077 distinct histories with the same manifest and harness.
Repeated deployment prerequisites count in the schedules below.

| Selection | Passed / scheduled | Passed steps / scheduled steps |
| --- | ---: | ---: |
| MongoDB default | 3,247 / 3,323 | 37,328 / 37,616 |
| MongoDB fault and observer suites (7) | 506 / 506 | 4,869 / 4,869 |
| Private C driver selections (29) | 592 / 645 | counted by program |

The default selection had 76 failed steps and 212 subsequent unchecked
steps. No history was blocked. The 31 open source comparisons differed.
Three of 124 additional published predictions and all ten examples
matched. The 53 C program failures include 36 URI expectations. The
independent release-specific URI examples carry no credit toward
those 36 expectations.

The following focused runs used later specifications and leave the
frozen numbers above unchanged.

- `dfd571b30255a167` passed 64 histories and 313 steps for point queries,
  group initialization and text disjunctions. Seven additional readings
  disagreed.
- `3cd9e55aa6511895` passed 76 histories and 696 steps across diagnostics,
  cache, capped collections and defaults. All 21 additional predictions
  disagreed.
- `be41f860328a0b35` passed 49 session and access histories and 651 steps.
  Ten additional checks of incomplete selectors and owner filtering
  disagreed.
- `a92c0ec66540294d` passed 37 profiler and write block histories and
  289 steps. Thirteen additional predictions disagreed. Explicit release
  with the original reason restored ordinary updates.
- `6235d499ed8db131` passed all 1,758 offline tests and 20 cluster
  parameter histories with 120 steps. The eight additional checks of
  compound rejection, prior values and standalone rejection disagreed.
  The [decision ledger](reviews.json) records 82 of the original 117
  questions.

### MongoDB placement, storage and identity reviews

The following measurements were made on the indicated contract revisions.
Additional published predictions are scored independently in each run.

- `24dfcd702ebbb6df` passed 38 histories and 341 steps twice, including
  repeated server-side read deadlines, authenticated access and write
  stage controls. Eleven additional predictions disagreed each time.
- `9c16c5dd32e13d5e` passed 36 histories and 208 steps on clustered
  collections, locks and background validation. One of eleven additional
  predictions matched.
- `8f3b6ebb059920a6` passed 19 histories and 193 steps for current
  operation filters and automatic compaction. Three additional predictions
  disagreed. Four of seven rotation histories failed on missing comments
  in the logs, leaving seven of fifteen steps passed.
- `9fe3aeb513b186c6` passed 31 index histories and 656 steps across a
  standalone, a router and both shards. Six of twelve additional checks
  matched. Order matters for mixed wildcard and missing index names.
- `ab1d995083ff30d4` passed 71 histories and 1,148 steps on router
  options, partition admission and placement. Three of 25 additional
  predictions matched. The range suite passed 23 of 24 histories and
  261 of 265 steps. The server accepted a hashed `find` selector for
  `clearJumboFlag` despite the published restriction.
- `4c850c87857e70a9` passed 12 distribution histories and 339 steps.
  Nineteen of 34 additional exact byte predictions matched. The release
  check independently binds each owner's average and record count.
- `ecd41b579658b4d5` passed 33 resharding and recovery histories and
  595 steps. Both additional predictions about collation omission
  disagreed. The owner suite passed 14 of 15 histories and 227 of 232
  steps. Empty shard removal completed with the balancer disabled. The
  first voter sync run passed one of two histories and 19 of 21 steps.
  The requested source was still the primary at the deadline. The
  unchanged repeat passed both histories and all 21 steps.
- `8d600b1536112aa7` passed 1,766 offline tests and all 53 MongoDB
  histories and 377 steps for identifier keys, stored keys and logout.
  Both additional key restrictions disagreed. Nine of ten socket programs
  passed. The documented millisecond deadline exceeded a one-second
  guard. The separate microsecond case passed. The ledger covers 105
  of the original 117 questions.

### All 117 initial source questions classified

- `5b733275bb81f1f9` passed seven handoff histories and 250 steps.
  Both successful deliveries on a replacement router returned an
  empty recovery token. The explicit repeats failed with code 251
  and the transient label. Both balance pairs showed one transfer.
  Neither unconditional repeat-success prediction matched.
- `c9331955cbcfe5da` passed eight error histories and 28 steps.
  The driver passed 8/11 metadata, 9/10 exhaust, 2/3 error API and
  12/15 insert programs. Eight new 2.6.1 checks passed. The paired
  protocol and public predictions failed in all eight cases.
- The first GridFS revision `30ea5215f82ebe88` passed 21 MongoDB
  histories and 849 steps. Private peer results were 2/3 for file
  removal, 4/7 for short writes and 4/7 for upload errors. Three
  projected ids exposed a noncanonical BSON array. The release
  status cases correctly predicted the integer one, then both failed
  because the adapter derives its Boolean by comparing that status
  to zero. Keep both observations.
- `7b691d2a67fb024b` passed 1,768 offline tests and eight MongoDB
  partial transfer histories with 211 steps. Both 2.6.1 status
  predictions now pass and both public zero predictions fail.
  The [ledger](reviews.json) records 64 release decisions, 20 retained
  requirements, 15 driver decisions, eight interpretations, five
  guarantees, four profile distinctions and one correction. This
  resolves the original review list. Upstream mismatches and the
  declaration inventory remain separate work.

- A frozen audit at `7b691d2a67fb024b` reconciled 4,133 histories
  across 37 digest-verified reports. MongoDB passed 3,343 of 3,376
  default histories and all 506 control histories. Of 38,340 default
  steps, 38,271 passed, 33 failed and 36 went unchecked after a
  failure. All 4,869 control steps passed. The C driver passed 609 of
  663 programs. No history was blocked. This checkpoint predates
  the separate primary catch-up profile.
- `69ba6bb831432d53` passed 33 collection identity histories
  (403 steps) and 40 statement identifier histories (240 steps).
  Cover exact, retired and unrelated identities across 11 commands.
  Preserve per-item write failures. Check statement bases, lists,
  placeholders and invalid lengths.
- `0410c7dcdf92c89c` passed 14 private CRUD replay histories
  (45 steps) and four restricted administration histories (37 steps).
  The positive replay inputs are bounded by a separate fixture policy.
- `88b662d02bde9fe4` passed two primary catch-up histories
  (32 steps each run) on four runs and both voter synchronization
  histories (21 steps). Confirm each member's replication position
  before election, then check votes, catch-up, abort and rollback.
- `35cf6b2a0d7133a6` passed 25 of 27 encrypted catalog cases.
  The removed ECC option failed and a failed compaction retained
  its renamed queue. After reviewing the driver removal and coordinator
  declarations, `3c7962b2f00e15ff` passed 1,777 offline tests,
  all 27 expanded cases (268 steps) and five access and declaration
  cases (41 steps). Check UUID continuity and retry cleanup. This
  covers empty metadata with inert binary input only.

- `adf2ace85c68e749` passed 1,778 offline checks and 30 catalog
  histories (291 steps). Three C helper programs checked all command
  events, both clustered state collections, supporting indexes, failed
  owner creation and repeated cleanup without enabling automatic
  encryption.
- In `4649def16951ea87` two metadata requests incorrectly asked
  findAndModify for a postimage. The supported operations table
  requires a preimage and forbids a projection. Both positive and
  rejecting cases passed on rerun. A multi-delete on plain fields
  succeeded although the encryption feature table excludes that use.
  Keep that comparison separate in the supplemental ledger.
  `7b130bd95b7f7831` passed 1,782 offline tests and all 47 MongoDB
  histories (559 steps). The independent rejection check failed.
  Both documents were deleted and all state collections remained empty.
- In `a0eac480c573eda8` 25 of 26 declaration cases and all six
  conversion histories passed. The release example disables the primary
  index only in the local database. Added both contexts, repeated explicit
  builds and startup controls for record ID replication. At
  `ab9a5b55d9ffd478` all 1,786 offline tests, 27 declaration histories
  (128 steps), six storage histories (39 steps), 14 replay histories
  (45 steps) and four restricted administration histories (37 steps)
  passed. The temporary collection fixture is limited to a fixed create
  entry and three same-database rename options.

- `1702065ba22c3acc` passed 1,789 offline tests, 14 storage
  histories (76 steps) and 47 diagnostics histories (296 steps).
  All nine independent public comparisons in diagnostics differed.
  Use the declared dataSize reply fields and exact range limits.
- `776c516a2ac20b09` passed 1,792 offline tests. The separate
  enabled replica group passed both histories and 45 steps including
  all 500 record IDs across three members, oplog identities and removal.
  The catch-up and voter synchronization groups passed 32 and 21 steps.
- `63645c254a8d5512` passed 1,794 offline tests. The active index
  schedule passed two histories and 25 steps. The live quorum group
  passed four and 43. Check the same build UUID before commit and a
  usable hinted plan afterwards.
- `cb9dc3ac24273681` passed 12 of 14 role resource cases. The pinned
  privilege parser tests establish the implicit database selector for
  the two bucket wildcards. `5d83e9b79305d62e` passed 1,796 offline
  tests, all 16 expanded cases (212 steps) and seven role histories
  (82 steps). No test role was assigned to an account.
- `3d0f5ad865a067dc` passed 1,799 offline tests. All 47 empty timestamp
  histories (127 steps), ten bulk histories (40 steps) and 12 Stable API
  histories (94 steps) passed. Four independent Stable API comparisons
  differed.

- `7e50270f39fa9557` passed 1,803 offline tests. All 34 scan
  histories and 227 steps passed, including the final deleted key,
  restart, time-series buckets and oplog timestamps.
- `b6ecc02cc7b770d0` passed 1,805 offline tests, all 36 legacy
  histories and 132 steps. The variable shape tests check each
  required and optional field and verify unchanged data after failure.
- `05b26e6d634a97ee` failed the seven explicit UUID submissions
  on the ordinary replica. A direct external shard request also
  failed. These observations give no positive client credit. For the
  release fixture, the router reports sampling rates and the shard
  reports bytes. Wait for the matching UUID on both before submission.
  `0ef86a8f67d58ac4` passed 1,808 offline checks and all 17 histories
  and 187 steps including the independent internal shard connection.
- `5ba1340d2f56ea06` passed 1,814 offline tests and all 32 greeting
  histories (44 steps). The 512-byte subdocument and 128-byte UTF-8
  name limits are independent. Inspect the original metadata after a
  rejected change. The release crosswalk now separates internal
  handshake witnesses and enumerates 512 command-specific and 19
  shared reply paths. A named field predicate alone does not prove
  complete semantics.

- `c1419656ea479108` passed 35 of 36 request metadata cases.
  The replica status identifies an empty sync source. The published
  host rules allow the default port on a serialized empty hostname.
  `7ac1a32ef8aa3107` passed 1,817 offline tests and all 36 histories
  (105 steps), with an explicit counterexample for other ports.
- `50b55c15dc18fb03` passed 12 of 13 index reply histories.
  Apply the release planar index numeric conversion at both range
  bounds. `32d257b92e78c7ef` passed 1,819 offline checks and all 13
  histories (98 steps).
- `47e8dbcd9f07ccd7` passed 1,821 offline checks, 13 cursor metric
  histories and 34 steps. Verify per-batch 64-bit counts and omission
  independently for each command.
- `5d326cf4d8df324d` passed 1,823 offline checks and 20 internal
  exchange histories (70 steps). Check complementary round-robin
  consumers, broadcast copies, both range orders, MaxKey and 14
  rejection paths. The complete schedule has 4,592 histories.

- `2136da95d733fce8` passed 1,826 offline tests and 35 histories
  (152 steps) including anonymous parent selectors, both child
  formats, interrupted commits and routed recovery. An invalid child
  selector left the child eligible to commit.
- `48fef77dd129cc5d` passed 14 of 24 histories. Each preparation on
  an ordinary replica failed with ShardingStateNotInitialized. Use the
  published direct shard procedure on the only member of an initialized
  config shard and keep unprepared cases on a regular replica.
  `dc239a2f91762c40` passed 1,831 offline tests and 24 histories
  (219 steps). Preparation steps are counted separately from manual
  command coverage, including the repeated timestamp check.
- `119b06add88e0ed8` passed 26 of 29 histories. The published
  ordinary write tests require omission on initial submission. The
  separate optional bulk vector may also be empty. Require exactly
  the executed IDs after replay in either case. `d35969b3cf74f1f7`
  passed 1,835 offline tests and all 29 histories (198 steps).

- `0af3224b5a1acb5f` passed 1,837 offline checks, 12 migration
  histories (339 steps) and 16 partition cleanup histories (648
  steps). Check donor deletion before return and eventual deletion,
  including moves by chunk and by range.
- `c0b413569d1ac033` passed 1,839 offline checks and eight applier
  histories (134 steps). Move a collection and unshard at both task
  limits. Reject zero, 257 and a string.
- `68d53a7fdfb52508` passed 1,841 offline checks and nine alias
  histories (154 steps). Require the actual alias on the wire.
- `62ede3a1111059a6` passed 22 of 24 sharding histories. Follow the
  manual's requirement to drop an incompatible unique index before
  refining a key. Check the removed initial chunk option by counting
  chunks on one shard, keeping old syntax distinct from its effect.
  `6e3c4fe95049be16` passed 1,845 offline checks and all 26 histories
  (222 steps).
- `3a33d2a04d75f2b2` passed 1,847 offline checks and all 26
  resharding histories (274 steps). Check the final ranges, tags,
  replacement identifier and repeated forced request.
- `fb5001d299660433` passed 1,850 offline checks and 17 external
  data histories (18 steps) using private named pipes and BSON.
- `4472a09b77740c25` passed 19 of 20 stream histories. An empty
  namespace ended an ordinary pipeline before the shard check.
  With populated sources, `a5ea5ff4a4fed926` passed 1,853 offline
  checks and 20 histories (238 steps).
- `74dfd2dbb2a84a1f` passed 15 of 18 histories. The shard acknowledged
  all three phases. An ordinary replica also accepted each phase with
  confirmation and the existing version. Check the shard-only field
  restriction independently of the same-version no-op interpretation.
  `96126046579b4d76` passed 1,856 offline checks, 18 histories and 84
  steps. All three independent rejection checks differed. The full
  4,754-history manifest includes every non-internal input path in the
  pinned declarations. Some occur only in rejections.

- `0f310f55dda87c9a` passed 24 supplied upsert histories. With
  mixed batches `5b705ae76940843f` passed 1,860 offline tests,
  32 supplied histories (96 steps) and 10 bulk histories (40 steps).
  Verify the upsert indexes and effects on either side of an error.
- `499e9c6507db2a49` passed 1,863 offline checks and 11 histories
  (59 steps). The private shard accepts measurement and index
  operations on rewritten time-series names. Check the resulting rows
  and index keys again through the router.
- `5d0db1af45620466` passed 1,864 offline checks, 35 sampling
  histories (311 steps) and the 11 rewrite histories. Restore the
  original query and collation for the stored sample while executing
  a single-document operation on the shard. Bulk coverage here only
  checks the forwarded command and data.
- `a27c686e61811627` passed 1,867 offline checks and 21 histories
  (103 steps). Use seven typed partial sum and mean vectors with two
  engine settings. Check broadcast, merge and hybrid view restrictions.
- `216e9a1e06259b7f` passed 1,871 offline tests and seven versioning
  histories (68 steps). Read identities from the catalog, reject stale
  versions and observe the scope of cache invalidation. All 688
  command-specific input paths now have a literal wire example.
  601 occur with a successful command envelope, 87 only in other
  cases. Of 60 shared paths, 43 have such a success and 17 are absent.

- The full frozen run
  at commit `7036830b7`, contract `96126046579b4d76`, reconciled
  39 reports for 4,754 distinct histories. MongoDB passed 4,023 of
  4,057 default histories and 43,227 of 43,298 steps. 34 failed and
  37 subsequent steps went unchecked. No histories were blocked.
  All 510 separate controls passed (4,946 steps). The C driver
  passed 609 of 663 independent programs. The same 54 failed as at
  `7b691d2a67fb024b`. All ten exact published examples matched.
  32 of 277 separate comparisons matched.
- The one new default failure at that checkpoint concerned a
  `singleShard` counter on the original router after token recovery.
  Three isolated reruns of that frozen suite passed all five histories
  and 68 steps each. The cause is unconfirmed. With a fresh pair per
  recovery at `84222294d`, 1,880 offline checks passed, as did eight
  recovery histories (98 steps) and three ordinary two-router
  histories (46 steps). Retain the zero increment requirement.
- `dd3daa3c8d533139` passed 1,874 checks and 15 transaction histories
  (106 steps). Test stale attempts, persistence of a nonzero counter,
  omission at zero and continuation of a cursor on the participant.
- `e9cfc4dbb3d99503` passed 19 of 22 shared metadata histories.
  Distinguish the generic object declaration from the common parser,
  the UserName value parser from an ordinary object, and a direct
  insert from a routed creation. `d431bd5bb3d92b1f` passed 1,877
  offline tests and all 22 histories (93 steps). Both separate
  rejection checks differed. All 60 shared paths have examples,
  including the malformed user field.
- `c8750322113ccb09` passed 1,879 checks, five database size histories
  (33 steps) and 47 diagnostics histories (296 steps). All nine
  existing independent comparisons in diagnostics differed.

### Shard workload and member discovery

- `05247fb6700af06d` passed 1,883 offline checks and all five workload
  histories (51 steps). Check eight recorded samples by ID before
  predicting 100 counters per operation family. The command suite
  passed 21 histories (87 steps). The inventory then had 601 paths
  with success requests and 87 with only other outcomes. Every one
  of the 688 release request paths had an example.
- `9639eedab5958fe5` passed 1,886 checks. Use the
  [published replica layout](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/replsets/check_replication_hello_response_fields.js#L107-L118)
  for the separate `member-discovery` suite. All 19 steps passed,
  covering three spellings, hidden and visible addresses, write
  positions and role-specific omissions. The other two voter controls
  also passed all 77 steps.
- `cab8a956bbfa5304` passed 1,889 checks and all 55 focused histories
  (246 steps). Authenticate from the first certificate greeting,
  check the effective read grant and verify logout. Preserve the
  Boolean manual type and identify the release
  [asUserFragment spelling](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/auth/role_management_commands_lib.js#L280-L299)
  separately. Check the descriptor before and after a rejected
  mutation and after explicitly clearing it.

### Snapshot and catalog reply checks

- At `882f800bb76a05a6` all nine snapshot histories and all 20 exchange
  histories passed 150 steps. MongoDB returned complete old batches
  on existing cursors across an update and an index build. After the
  index build both new historical reads on untracked collections
  encountered SnapshotUnavailable. Preserve two independent public
  checks and the [release exclusion](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/sharding/sharding_non_transaction_snapshot_read.js#L148-L156).
  The field ledger shows a forbidden parent separately from a direct
  field omission. It records no child observation for those exclusions.
- `eaaaad6e6db7c049` passed 1,897 checks and all 24 shared-argument
  histories (120 steps). The four stronger readings differed. A vendor
  test deleting optional metadata does not require every reply to
  supply it. Both shard build and database inventory replies omitted
  the optional commit position. The participant suite passed 16 of
  16 histories (115 steps). Member discovery passed 20 steps twice
  after waiting for an actual writer in addition to agreement on the
  announced address.
- `ea6f78d4a549407d` passed 1,901 offline checks. All five index
  histories (53 steps) and seven metadata histories (67 steps) passed.
  The existing pair of strict API comparisons still differed.
  Distinguish columnstore under the disabled default and the explicit
  flag. Check that dropDups cannot remove a row and verify the stored
  measurement key order and originalSpec in both directions. The three
  unmentioned reply paths all belong to createSearchIndexes.

### Query statistics and search

- At `523148d3b9c408e6` MongoDB passed the four fully sampled
  histories and 42 steps on its own standalone. All 12 `asOf` values
  differed from the manual's Timestamp examples. The
  [release time checks](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/libs/query_stats_utils.js#L224-L258)
  require nonzero time readings. Keep a separate strict example check.
  Changing the filter literal produced one query shape with three
  executions, including a zero-row result. A partially read cursor
  counted three delivered documents on kill and five on exhaustion.
- At `0c5ddcea57912d16` all 1,911 offline checks passed. The
  search-service suite passed 11 histories and 74 steps, including two
  libmongoc histories for the vector operator in expression position.
  The [published projection and group cases](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/aggregation/bugs/server6238.js#L9-L15)
  distinguish error 31325 from InvalidPipelineOperator. The actual
  vector stage ran alone and inside a union. The unconfigured search
  suites passed 11 and 41 histories respectively, 178 steps in all.
- An owned loopback service follows the
  [release index tests](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/with_mongot/search_mocked/text_search_index_commands.js#L182-L207)
  and [remote query fixtures](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/with_mongot/mongotmock/lib/mongotmock.js#L28-L60).
  The adapter checks forward requests against the collection UUID
  and fixed inputs. MongoDB executes catalog operations, cursor
  continuation, local ID lookups, metadata projections and error
  delivery. Remote hits, scores and receipts are deterministic
  fixtures. No actual indexing, relevance calculation, eventual
  visibility or hosted deployment was verified.
- All 512 command-specific and 19 generic reply paths have an
  explicit disposition. Of the first set, 382 have required positive
  checks, 32 conditional checks and 34 direct absence checks. The
  remaining 64 are inside a forbidden parent with no child observation.
  The 688 command-specific inputs include 611 present in requests
  requiring a successful envelope. The remaining 77 need separate
  review of the intended outcome.

### What a failed reply leaves behind

- At `c795fd926d2938fe` four suites ran all 2,308 steps. Of these,
  31 failed in 29 histories. In particular, two additional pre-epoch
  date checks failed. After a complete mismatched reply the runner
  can now continue through independently specified postconditions.
  A missing binding, partial frame or transport failure still stops
  execution. The original failure always counts.
- At `a729513295743e19` the migration suite passed all 36 histories
  and 771 steps. Test both values of forceJumbo with oversized
  unmarked and labeled ranges. With secondary throttling and an
  unsatisfiable acknowledgement MongoDB reported error 100. In both
  range variants the catalog and physical copies showed the transfer
  had completed. The stronger no-effect reading failed six checks.
  One consistent outcome across all three observations is mandatory.
- At `4f0c36d9ea1253bf` both session suites passed all 38 histories
  and 557 steps. A users or roles pattern without a session identifier
  or digest closed both anonymous cursors. A named user in a direct
  user list closed neither. Keep all ten stricter comparisons visible.
- At `9851e83b5b6d04f0` all 1,924 offline checks passed. The
  forwarded-options suite passed all 9 histories including setup
  and 45 steps. On a private member, read projections, write filters
  and stored post-images used the supplied clock and let bindings.
  Query settings overrode a nonexistent index hint on find and
  aggregate. Removing the setting caused the expected failure.
  Of 688 command-specific inputs 667 now occur on requests requiring
  a success envelope. Of 60 shared inputs 59 do.

### Remaining literal arguments in the release declarations

- At `5574c8ed476ed1ab` the sample marker and replay suites passed
  36 and 22 histories respectively, 384 steps in total. A nonmatching
  original query on an internal insert did not filter the batch.
  Transaction oplog entries carry a full logical session identity.
  With that fixture correction, MongoDB returned all five distinct
  [published errors](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/replsets/transaction_ops_disallowed_in_applyOps.js#L83-L105)
  and kept the original row. On the administrative envelope even
  false prepare and partialTxn flags and a count of one were rejected.
  Keep the three literal no-op readings as independent differences.
- At `fe9610b08855fe92` 30 catalog histories and 25 shared metadata
  histories passed all 263 steps. A deprecated zero flags value left
  neither flags nor temp in collection metadata. Direct client use of
  either Boolean temp value failed. Replay has its own positive test.
  An internal read on the private member accepted a qualified user
  and role in audit metadata. Four stricter comparisons still failed.
- At `874d61d88d249dc2` the preset range fixture passed 26 steps in
  two histories. With test commands enabled, the replacement UUID
  owned one chunk spanning the submitted bounds. With the normal
  settings, rejection held even without an explicit initial count.
  The ordinary resharding suite passed 28 histories and 293 steps.
  Both suites ran concurrently and took about five minutes.
- All 1,931 offline checks passed. Every generic input (60) and
  674 of 688 command-specific inputs occur on requests requiring
  a success envelope. Of the latter, 88 have only internal handshake
  examples and four require the test router. The remaining 14 inputs
  have mandatory outcomes and named rules for 12 rejections and two
  successful shutdown exits. None receive ordinary success credit.
  Presence alone establishes neither option precedence nor effect.

### Authenticated retry and discovery programs

- At `16ccd3550de2d118` all 52 literal C driver handshake fixtures
  passed with the private pool observer. Each adjacent pair of source
  programs has identical connection-close instructions. Only its
  description differs. Test the distinct code 91 behavior separately
  in 26 extra programs. The initial adapter shortened server selection
  to one heartbeat interval. This caused 22 failures in those 26
  controls. Restoring the default selection window and using a
  one-second heartbeat for the extra controls brought all 78 through
  the same assertions in 41 seconds. Count two failed commands, four
  checkout starts and the exact published application events. Omit
  sensitive commands from those events as the unified format requires.
- At `c38ce2738f0b893f` all 1,940 offline checks and the repeated 234
  authenticated replica steps passed. Six of seven standalone cases
  passed. On authentication failure at checkout, the pinned public
  observer delivered connectionClosedEvent before poolClearedEvent.
  The [published order](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/tests/json/server_discovery_and_monitoring/unified/pool-clear-checkout-error.json#L102-L145)
  requires the reverse. Three isolated repetitions gave the same
  ordering. The control count, failure and empty final collection
  matched. Keep this case failed and expose only the callback names.
- In the assertion ledger 5,604 of 8,705 sites now have an executable
  mapping. The 745 newly linked sites come from 59 programs requiring
  authentication. The [pinned observer](README.md#authenticated-retries)
  supplies the public pool callbacks. Keep libmongoc's own exclusions
  and the remaining 3,099 gated sites and two ignored sites visible.

### Complete step accounting at the input inventory checkpoint

- Commit `fff563dbe`, contract `874d61d88d249dc2`, predates the two
  authenticated suites. Reconciled 4,951 distinct histories. All
  1,931 offline checks passed. MongoDB 8.0.38 passed 4,246 of 4,279
  default histories and 44,872 of 44,907 steps. All 35 failures in
  33 histories were checked. No step was blocked or left unchecked.
  In particular the two pre-epoch date arithmetic histories each
  exposed a second disagreement after the first.
- The 29 aggregation failures include four C driver histories. The
  others cover hashed zone bounds, four missing rotation comments
  and the removal state while draining is paused. The second
  commit recovery case passed this time. Keep its earlier failure
  visible. All ten published examples matched. Of the independent
  public checks alongside release-specific requirements, 32 of 308
  matched.
- The eleven separate MongoDB suites passed 513 histories and
  4,992 steps. The 29 isolated driver suites passed 609 of 663
  programs. Keep all 36 URI, one socket and 17 peer failures. These
  are separate verdicts for the pinned C driver.

### Private load balancer and pool programs

- On contract `74daa6533e049128` and again at `0f9df22653dc7fd0`,
  all 45 endpoint steps passed, including the checked C driver
  service getters. The ordinary endpoint control passed 14 steps.
- The six connection pool series added 36 programs and 487 checked
  source mappings. One commit operation explicitly ignores its
  result. The retry events and checkout count remain mandatory.
  Of 8,705 sites, 6,091 have a check, 1,828 require an additional
  deployment, 731 target other versions, 53 are deliberately skipped
  upstream and two are explicitly ignored.
- In two runs, 33 of 36 programs and all 36 setups passed. Both
  [cursor errors](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/tests/json/load_balancers/cursors.json#L346-L700)
  showed zero connections checked out before explicit close. Keep
  the required count of one. The network case also has a direct
  [pinning requirement](https://specifications.readthedocs.io/en/latest/load-balancers/load-balancers/#behaviour-with-cursors).
  The [authenticated case](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/tests/json/load_balancers/sdam-error-handling.json#L326-L391)
  reported pool clear after both close and checkout failure in three
  isolated repetitions. Preserve all three failures. The remaining
  observations in those programs, including activation counts,
  matched. Attribute these observations to the pinned PyMongo
  observer. Its independent standalone checkout discrepancy remains.
- All 1,950 offline checks passed. The 78 replica retry programs
  passed again.

### C driver discovery and service logging via the private proxy

- At `86297bd7085cc196`, all 1,954 offline checks passed. The four
  published cases and their separate setups passed all 74 steps
  twice. The command, selection, topology log and topology callback
  controls also passed 145, 67, 68 and 36 steps respectively.
- All 40 load balanced programs requiring an additional deployment
  now have histories. The ordinary-endpoint tests and the source's
  explicitly skipped case retain their separate status. The remaining
  420 conditional cases concern encryption (414) and OIDC (6).
  Of 8,705 assertion sites 6,123 have mappings, 1,796 require further
  deployment support, 784 are skipped or outside this version and
  two explicitly ignore both result and error.

### Public ClientEncryption key management

- At `9973453d7a6647f9`, the 21 key management cases and 21
  private replica setups passed 321 steps twice on Community
  MongoDB 8.0.38. The second run included 1,959 offline checks.
  The separate libmongoc 2.6.1 build uses libmongocrypt 1.21.3.
- These six C driver suites specify 92 more assertions. Each case
  has an exact source projection. The local provider creates data
  keys. The reads, deletes and alias updates use the published
  opaque documents. Extra reads check the whole stored document
  after the last alias is removed and after repeated deletion.
- 6,215 of 8,705 assertion sites have mappings. 399 conditional
  cases remain, including 393 encryption and six OIDC cases.

### Named local provider, custom material and cache lifetime

- Contract `2ee814db564a8a10` passed all 1,963 offline checks
  and all 505 key vault steps in 32 programs and 32 setups.
  The ten new C source cases account for 30 more assertions.
  A separate control repeats the published cache test with
  expiration disabled. These cases use only the specified local
  providers. Other declared KMS placeholders retain their gates.
- A valid public 96-byte input produced a stored key. The 84-byte
  variant returned a client error with no insert or UUID. Both
  named-provider directions and both cache schedules matched
  independently.

### Rewrap and write concern failures on private replicas

- At `dbb4883d7b385216` all 1,970 offline checks passed. All 39
  key vault programs and 39 private setups passed all 645 steps.
  Compare two published rewrap programs and five server injection
  schedules. The five installations, matching errors, activation
  counts and explicit cleanup are independently witnessed.
- On the first diagnostic run the application returned all five
  expected errors. Immediate majority reads still saw the previous
  documents. An acknowledgment failure offers no guarantee of
  majority visibility. The revised histories require one complete
  committed image before synchronization. They independently require
  the changed documents on the sole primary and on a later majority
  view after a separate acknowledged marker write. All five passed
  these checks in a focused repeat and the suite.
- Of 8,705 assertion sites, 6,262 have source mappings. 382
  conditional cases remain, including 376 encryption and six OIDC.
  The key vault programs account for 38 published tests and one
  additional cache lifetime control.

### A local OIDC exchange with real Community commands

- At `35c565c6ba6fcd3e`, 1,977 offline tests passed. The six
  no-retry cases and three additional C programs passed all 80
  steps. The key vault suites passed all 645 steps again. All 16
  functions in the public OIDC callback header have either a
  direct call or an explicit result check inside a callback.
- The [local peer](../../../tests/mongodb/contract/oidc_target.py)
  checks the callback data and the order of authentication messages.
  Successful SASL responses are scripted. Community MongoDB
  executes the application commands and supplies all one-shot
  failures, activation counts and collection observations. One
  cached reconnect leaves the separate SASL error unused. This
  supplies no evidence for Enterprise identity validation.
- The six programs map 33 further assertions. Of 8,705 sites
  there are 6,295 with an executable mapping, two source ignores
  and 2,408 gated sites. All 376 remaining conditional tests
  concern encryption.

### Queryable Encryption with explicit inputs

Contract `eccccbf6fe134c68` adds the eight published bypass assertions.
The four-event projection follows the C runner's explicit key vault
exception. The live check also requires the extra metadata lookup and
the exact key selection filter. The raw client checks subtype 6 and
the tag vector after the application client checks the plaintext.

The source extraction and both manifest builds agreed. All 1,980
offline tests passed. MongoDB 8.0.38 passed 17/17 steps in the two
queryable histories and 645/645 in the 78 key vault histories, including
the fresh replica setups. The published index now has 6,303 mapped
sites. Automatic query analysis is a separate prerequisite.

### Range queries and conditional contracts

Contract `d3e95b5a42cc443d` freezes 5,153 histories. All 1,986
offline checks, both hash seeds and the source comparison passed.
MongoDB 8.0.38 passed 1,338/1,338 steps in the 40 Queryable
Encryption histories and 645/645 in the 78 key vault histories.
Each count includes the fresh replica setup for every application.

The independent [conditional contracts](inventory/conditional.jsonl)
model 453 sites in all 159 published range correctness cases. Explicit
operations check 92 result cases, 28 singleton intervals and 30
rejections separately. Nine cases require the automatic analyzer for
schema-specific type errors. The published cases retain their original
gate. A further 216 conditional cases still need source models.

The seven [C prose programs](mongo80/qe_prose.py) check all applicable
examples across date, int, long, double and decimal, including both
precision modes. Neither the live server nor a recorded ciphertext can
supply an expected value. The runner submits the next call only after
checking all handles returned by the current call.

### Full reference audit after the protocol suites

Commit `c5536db82`, contract `35c565c6ba6fcd3e`, reconciled 5,132
distinct histories. All 1,977 offline tests passed. MongoDB 8.0.38
passed 4,246/4,279 default histories and 44,872/44,907 steps.
The 35 failing steps in 33 histories matched the input inventory
checkpoint exactly. The 18 other MongoDB suites passed 845/849
histories and 6,391/6,395 steps. No step was blocked, unconfirmed or
left unchecked. All ten published examples matched. The independent
public checks matched on 32 of 308 observations.

The Python observer disagreed with the pool-clear ordering in one
authenticated checkout and one balanced checkout. It released the
pinned connection earlier than expected in two error cases. The
29 isolated driver suites passed 609/663 programs, with the same
36 URI, one socket and 17 peer discrepancies as before. Neither the
observer nor the isolated driver verdicts establish a server defect.

### Range CRUD across seven BSON configurations

Contract `7187913d8d6ee2df` adds all 35 automatic CRUD source
projections and 35 independent explicit C programs. The source checks
cover 194 conditional cases and 803 assertion sites. All 1,989 offline
tests and both manifest builds passed. MongoDB 8.0.38 passed 110/110
histories and 2,812/2,812 steps including the replica setups. The
plaintext replies, raw tags and independent final values all matched.
The automatic analysis requirement remains gated.

### Field maps and catalog helpers

Contract `66f60dcc96f318c0` checks 211 conditional source cases and
981 gated assertions. The published field map, default range and ten
catalog scenarios are covered by separate local programs. All 1,994
offline tests passed. Independent exports matched on 5,203 histories.
The private MongoDB target passed 140/140 Queryable Encryption histories
and 3,089 steps including fresh replica setups. It also passed 30/30
encrypted-catalog histories and 291 steps. The late state collection
name error preserved the two earlier clustered creates.

### Collection validators and partial indexes

Contract `e048403b0064eb7c` passed all 1,997 offline tests, including
source validation of the 14 new cases, and reproduced 5,211 manifest
entries. The conditional inventory covers 225 cases and 1,024 sites.
MongoDB 8.0.38 passed all 156 histories and 3,223 steps in the
Queryable Encryption run. The eight new histories require the
persisted catalog definitions. The six automatic comparison
rejections have source checks only.

### Equality, missing keys and alternate names

Contract `12b100dbea867716` adds 14 source contracts with 94 assertion
sites. This brings the source total for the gated families to 239/375
cases and 1,118/1,616 sites. Of the 239 cases, 221 have separately
runnable counterparts. The error from querying an unindexed field
still requires automatic query analysis.

The first explicit pass succeeded in 11 of 13 histories. It attempted
Indexed encryption by alternate name and sent an untranslated field
name to create. The pinned libmongocrypt option checks and tests, the
8.0.38 field declaration and the IDL error table distinguish these
operations from automatic translation. Both original attempts now
have separate rejection histories. They require a client error with
no command, or server error 40415 with just the state collections left.
Positive histories first verify the complete key by majority lookup.
They supply its checked UUID to the explicit API and the fields map.

The 15 new histories passed 385 steps. All 2,001 offline tests passed.
On MongoDB 8.0.38 the complete queryable suite passed 186/186 histories
and 3,668/3,668 steps including setup. The key vault regression passed
78/78 histories and 645/645 steps. The manifest reproduced 5,226
distinct histories from two hash seeds.

### Encrypted bulk replacements and compaction

Contract `fd94839e3ccdaa71` adds five conditional cases and 25 sites.
The conditional inventory covers 244/375 cases and 1,143/1,616 sites.
There are 226 separate local checks of their semantics. Two hash seeds
reproduced 5,231 histories.

One initial check assigned the automatic driver's error substring to
the submitted two-replacement batch. The automatic test retains that
substring. The 8.0 manual prohibits the submitted batch and the release
error table names InvalidOptions. For the explicit check, classification
as status 72 is a release hypothesis corroborated on MongoDB 8.0.38.
The error reply and exception must agree and the plain client must find
the collection empty. The first pass confirmed this postcondition too.
A successful replacement preserves both neighbors.

The C encryption library handles compaction without query analysis.
Range insertion uses an explicit payload first. Compaction takes only
the collection name from the caller. Require the driver to supply the
published opaque values and include the schema only on the range case.
The plain command lacks the required field and fails with 40414. Event
checks now cover both started and succeeded commands in these histories.

All 2,007 offline tests passed. The MongoDB queryable suite passed
196/196 histories including setup and 3,803/3,803 steps.

### Key provider options, key rotation and typed fixture correction

Contract `59e4b288f3f7c95f` adds 32 provider cases with 99 assertion
sites. Three cases cover only configuration. The conditional inventory
now specifies 276/375 cases and 1,242/1,616 sites. There are 229 local
counterparts. No cloud services or external credentials were used.

The pinned C driver tests omit masterKey in two KMIP creations. The
C option documentation and driver specification require the document.
The model distinguishes the documented precondition from the driver's
construction of the provider field when no other options are supplied.
Credential substitution is symbolic and leaves literal and omitted
fields untouched. The local invalid master key test passed 13 steps.

Two additional histories passed 44 steps. They check updates by UUID
regardless of statement order, the exact stored material, failure with
no partial writes and fresh-handle decryption. The missing-provider
analogue uses only local providers. External KMS error behavior remains
conditional.

A follow-up BSON audit found that four inputs modeled the canonical
Extended JSON int32 zero in the status field as a subdocument. This
affected 79 history digests even though earlier checks had passed.
The decoder now requires the canonical int32 representation and tests
round-trip all four inputs through BSON. We also restored the profile
order required by the deployment test. Two hash seeds reproduced all
5,234 histories. All 2,016 offline tests passed on the corrected inputs.
MongoDB 8.0.38 passed 84/84 key-vault histories, 714/714 steps, and
196/196 queryable histories, 3,803/3,803 steps.

### Classic encryption types and operation restrictions

Contract `03d432a0925a94cd` models 323/375 conditional tests and
1,394/1,616 sites. There are 248 separate explicit counterparts.
An additional 29 operations in 16 other cases have server controls.
The original automatic prerequisites and error messages remain visible.

The two local and named-provider examples passed 56 steps with exact
deterministic values, a bound randomized payload and independent
decrypted and raw reads. The type programs passed 118 steps after
closing the C adapter's encryption options before starting decryption.
Eleven of 22 inputs were accepted for deterministic encryption, 17 for
randomized encryption. The published example at tests/17 in types.json
has an encrypted_null field with the literal true. The source mapping
preserves both the literal and the expected error. No explicit case is
claimed for this mismatch. The local programs check actual null too.

The first server control run passed 12 of 13 histories. The array
filter below a BSON encrypted field failed at item zero with BadValue
and the non-array diagnostic, leaving both documents unchanged. The
release test for UpdateArrayNode prescribes this non-array error.
The independent control now requires code 2 and that field-specific
message. The automatic case retains the encryption-specific text.

All 2,024 offline tests passed, and MongoDB 8.0.38 passed all 230
histories and 4,126 steps of the queryable profile including setup.
Two hash seeds reproduced 5,251 distinct histories.

### Classic encrypted CRUD

Contract `d8ee13249177d518` adds 36 source cases with 169 assertion
sites. It now specifies 359 of 375 conditional cases and 1,563 of
their 1,616 sites. The public cases include 274 with an explicit
local counterpart. The two bypass examples have identical options
despite their different descriptions. Both refer to the same local
history. An extra program explicitly supplies a schema map.

The two manifest builds agreed on all 5,277 histories. Four focused
unit tests and all 26 new histories (782 steps) passed with the
pinned driver and Community 8.0.38. The checks include a three-command
ordered bulk, cold key lookups, one getMore, findAndModify preimages,
raw storage following updates and one missing-key rejection. The
strict registration check covers the complete encrypted program,
including its bulk handle lifetime. Automatic analysis errors keep
their original prerequisites.

### Complete conditional source inventory

Contract `27a95e9e14852b01` specifies the remaining 16 conditional
cases. All 375 have source models covering 1,616 gated sites. The
new checks enforce an exhaustive partition by file and test index.
They verify each applicable site without assigning a live verdict.
Across all 1,629 cases there are 910 ordinary and 148 conditional
cases with histories, these 375 additional conditional models, 188
version exclusions and eight author skips.

Of the 375, 279 refer to 124 distinct local programs. Another 16
refer to 13 controls covering 29 individual operations. No local
counterpart is claimed for the other 80. The new provider cases
reconstruct the placeholder configuration, alias, field and selected
key, typed result or error and any required events and outcomes.
External provider operations were not run.

The five new histories passed all 69 steps on MongoDB 8.0.38. They
test a collection with no validator, a local schema map and the three
published binary read cases. The check for each error requires the
client encryption error domain, no returned record and unchanged
raw contents. Both hash seeds reproduced 5,282 distinct histories.
All 2,033 offline tests passed.

### Linkage and local driver functions

On contract `e196a24bc2f00af3` both pinned C driver builds passed
769 prototype checks and 767 direct links. Each exposed the separate
OpenSSL constructor. Both lack the two deprecated cursor hints.
Those entries name their replacements and remain in the ledger.

The first local run passed six of seven programs. The revised scan
contract distinguishes a stream factory that returns no stream from
a subsequent connection failure. Only the latter sets last_failed in
the scanner path. The positive wait between two setup calls is now
required when rescanning is enabled, and disallowed on a single try.

The seven programs passed all 68 calls. Two hash seeds agreed on
5,289 histories and all 2,038 offline tests passed. The matrix now
includes 613 public functions in deployment histories and another
88 in isolated processes. The other 66 linkable declarations concern
encryption. A local call cannot establish server support.

### Encryption options and version boundaries

Contract `10ad8753bbc633a7` has 5,313 distinct histories. The first
offline test exposed shared mutation of the query document in the
new negative cases. Copying the document before changing its type
restored independent positive and negative cases. The manifest was
rebuilt before the first deployment run.

Both builds of the catalog histories passed all 44 programs and 347
steps on 8.0.38. These include 14 negative query-type declarations.
The combined snapshot passed 2,042 offline tests and 17 local C
programs with 216 calls. The new programs select 42 option functions
and six KMS callback registration and identity functions. The ledger
has 749 of 767 linkable public functions with a modeled call.

### Full reference checkpoint and on-demand providers

The single-revision reference audit at `c69eb27cf` (contract
`27a95e9e14852b01`) reconciled 5,282 distinct histories. Of 4,279
default histories 4,246 passed, with 44,872 of 44,907 steps. The
35 failed steps in 33 histories were unchanged since the previous
audit. All subsequent steps ran. Separate public checks matched
33 of 308 times and all ten narrower examples matched.

Of 1,147 scheduled histories in 19 additional MongoDB suites, 1,142
passed, with 11,560 of 11,565 steps. These totals include repeated
setup. Besides four known pool observer discrepancies, a monitor
network error test recorded five entries into a four-use failpoint.
In 20 fresh runs the exact count passed 15 times. In 25 more, it
passed 18 times and every other predicate passed all 25 times when
checked separately. Retain the exact count and the failed verdict.
The 29 isolated C suites passed 609 of 663 programs. Their set of
failed programs was unchanged.

Contract `7495e3a046162f25` adds 20 programs. Eight creation
histories passed 109 steps on 8.0.38 including partial catalog state.
The initial draft predicted a vault query before a failed callback.
The pinned library requires credentials before requesting key
documents. The corrected 12 histories passed 201 steps, including
the absence of a vault lookup on all four automatic failures. Both
hash seeds agreed on 5,333 histories. All 2,046 offline tests passed.
The public function ledger now covers 759 of 767 callable declarations.

### Public driver call coverage

Two independent hash seeds agreed on 5,344 histories for contract
`58cac598b095e8f8`. All 2,050 offline checks passed. On a private
8.0.38 replica, five pool programs passed 92 steps. Their command
events distinguish the pool that actually issued each find and
endSessions. Six refusing connection callback histories passed 99
steps, including explicit and automatic paths, with no KMS stream.

The matrix now has 633 declarations selected by deployment programs
and 134 additional ones in isolated programs. This covers all 767
linkable public functions. The test rejects a missing selection and
checks the two unexported cursor hints separately. This milestone
does not establish that every call passed, that every argument has
been exercised or that a separate KMS service is compatible.

### Input forms without shell templates

For contract `01de8b839981e8b2` the source check verified 1,835
documents, the manifest contained 5,345 distinct histories, and
2,054 offline tests passed. All 38 manual templates still have their
own checks. Five supplemental inputs from the 8.0 declarations, the
authentication specification and a concurrency test cover all three
other pages. A rejected applyOps authorization sentinel is counted
separately. Each form has a positive witness using its source rule.

The live oplog suite passed 22 histories and 69 steps. The separate
public alternatives disagreed on all three reserved fields. X.509
passed 14 histories and 99 steps. Five diagnostic histories passed
20 steps. The direct address came from the requesting socket and was
checked again via currentOp. Two of four public alternatives for
lock reporting matched. The GridFS suite passed 112 histories and
3,231 steps. It now checks an unindexed command, the subsequent
indexed success, three distinct data errors, and unchanged documents
with independent checks for the unaffected file.

### Validate declared input forms and preserve timing failures

Contract `d75a993bb9adf27f` has 5,345 distinct histories. All 2,060
offline checks passed. The new audit inspected 688 command paths and
60 generic paths. It checked 23,794 supplied values, identified
19,388 with custom parsing or validation and 23,744 ignored here.
Of 142 outside values, 141 occur across 111 paths in commands with a
required error. One scalar `$audit` value requires two independent
readings of the declarations. The shared argument suite passed 25/25
histories and 124/124 steps. All four additional public predicates
disagreed.

A full test-command run passed all 85 steps. The timing discrepancy
remains reproducible. In 30 isolated runs on the preceding full
audit revision, the 500 ms response came early eight times and the
80 ms response came early 24 times. The minimum observations were
499.743873 ms and 79.544564 ms. All replies, cleanup and readback
matched. With the revised runner ten independent delay histories
retained five early replies across four histories, including one
with two failures. The report auditor accounted for all 70 steps,
including all ten readbacks, without lowering either bound.

### First arguments on every current command

Spec `345f064b1efab076` retains the 5,345 histories under both hash
seeds. All 2,066 offline tests passed. Each of 158 current pages now
has one reviewed first argument. The 92 table rows, 38 templates and
three previous alternate sources are joined by 23 manual lines and
two release sources. Of 23,743 first elements, 23,741 fit the
selected forms. The malformed addShard request and unauthorized
applyOps sentinel have separate rejection checks.

The release view checks 18,401 values directly and 386 collectionless
forms separately. Another 192 require custom parsing, 2,627 are
ignored at this layer and 2,136 have no applicable declaration.
One applyOps sentinel is outside its declared array type. Each
literal spelling has its own count. All 41 live histories across
aliases, metadata indexes, shard analysis, member discovery and the
router passed all 534 steps. Two additional public router predicates
disagreed with this release.

### Write concern admission and data movement prerequisites

Contract `c3105e8e1ed1b91c` verified 1,842 source documents and
reproduced 5,363 histories under two seeds. All 2,075 offline tests
passed. The release tables cover every current page. Of 43 ordinary
test definitions, all 43 now have an explicit concern and a required
successful reply without a write concern error. Four of 107 negative
entries have a strict InvalidOptions check so far. Eight other skips
retain their original reasons. The time-series reference from updateUser
to updateRole cannot supply an updateUser witness.

The standalone cases require a command failure and unchanged data,
catalog or output state for each of three invalid concerns. A later
journaled request must succeed. The router cases distinguish an empty
concern from omission. The majority cases include an in-progress
index build and checks of both the shard key and permitted migrations.

In the first majority run (spec `5ff2c27d73b55750`), step 3 of
`wc_primary` returned IllegalOperation. The release cardinality and
interrupted shard addition tests identify the missing movement
precondition. The revised schedules check the flag directly. With
one shard require code 20 with or without the majority option. With
two shards the identical requests must succeed. Verify the primary
after each call on the config destination and also test the ordinary
shard as current destination. MongoDB passed 22/22 histories and
213/213 steps for admission and 4/4 histories and 43/43 steps for the
overlapping index build.

### Paired write concern rejections

Contract `bb2a538d4a17c7c7` accounts for 5,403 distinct histories.
All 2,077 offline tests passed. The suite pairs 73 added write
concerns with omission controls in the same state, including sessions,
catalog and cache operations, backup locks, open cursors, replica
configuration, profiling and routing. Each strict error is an
independent prediction based on the table classification, published
read command tests and the router test. The member discovery profile
adds a 74th command and checks that a rejected replica initiation
leaves the member unconfigured. Including the four existing checks,
78 of 107 unsupported entries have a required InvalidOptions response
without a write concern error.

MongoDB passed all 373 steps in 53 scheduled histories for the paired
suite and 22 steps in the four-member history. Of five additional
public checks, three on balancer compliance and one on default
omission disagreed. The separate lockInfo reading matched in this
run, after missing on the earlier 127-step standalone selection.

### Full reference run with the linked C interface

The [50 selections](validation/linked-driver.json) frozen at `08fd5430f`
covered all 5,344 distinct histories of `58cac598b095e8f8`. The default
selection passed 4,259/4,293 histories and 44,926/44,963 steps. The
other 19 MongoDB selections passed 1,204/1,209 histories and
12,183/12,190 steps. The C suites passed 626/680 private programs.
Three scheduled steps remained unchecked after failures. See the
[run notes](validation/README.md#linked-c-interface) for scope,
reproduction and source disagreements. No result for this digest
supersedes validation of later revisions.

### Every active command has a rejection

Contract `5143dc68f3956caf` has 5,413 distinct histories. The matrix
requires a command error for all 158 current command pages and both
a success and an error for 153. The remaining cases retain their
exit, cleanup or Enterprise prerequisites. Requiring one rejection
does not establish precedence or all invalid transitions.

MongoDB passed 15/15 scheduled histories and 253/253 steps after
2,083 offline tests. The new histories inspect direct and inherited
permissions and user metadata after graph cycles, invalid edits and
no-ops. They also check anonymous removals, three invalid names for
capped conversion and strict API checks on diagnostics and routing.
The four movement schedules check separate strict API and write
concern errors before submission and again during the active operation.
The original decision must still complete, with subsequent data
and placement checks. This brings unsupported write concern checks
to 85/107 commands. The run took 303 seconds including a real commit.

### Stable API command and continuation checks

Contract `e79c4149c9b007a3` has 5,716 distinct histories. All 26
listed commands and the independently declared bulkWrite command
have strict v1 success witnesses. Of 131 commands outside this set,
76 have a strict error witness. The certificate profile requires
anonymous status after a rejected write concern, an ordinary login
and a separate strict login with post-logout identity checks.

MongoDB passed all 301 scheduled histories and 1,974 steps for the
[continuation matrix](interface.md#stable-api-selection), including
replica setup, 100 cursor pairs and 200 transaction pairs. The
command selection passed 57/57 histories and 477/477 steps. One of
five separate public checks matched. The earlier versioned selection
passed 12/12 histories and 94/94 steps. Four public predictions of
InvalidOptions differed from the release-specific error. Each suite
passed 2,088 offline tests. The additional command matrix checks and
continuation tests passed together (16/16).

### Operational command admission

Contract `c4ba57e6e1957bb7` has 5,728 distinct histories. The 12
operational histories and their setups passed 16/16 scheduled
histories and 117/117 steps against MongoDB. All 2,094 offline tests
passed. Strict command exclusions reach 92/131 and unsupported write
concern checks reach 98/107. A rejected cleanup option does not
exercise recovery after a failed resharding.

The private TLS profile keeps the current leaf on both established
and new connections after each denied reload. Log rejection keeps the
same active file, exit rejection leaves the process responsive, and
interrupt rejection leaves the same observed insert blocked until the
valid cancellation. Search management requires silence on the private
service for rejected commands and a checked request on acceptance.
The resulting receipts establish no hosted indexing or ranking result.

### Strict command exclusions and advertised API metadata

Contract `3fa7735353ea69a3` has 5,739 distinct histories and 120/131
command exclusion checks. The manual and release test independently
define the strict command predicate. The [movePrimary declaration](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/src/mongo/s/request_types/move_primary.idl#L49-L60)
specifies no API version for the router command. Check the
[advertised versions](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/core/version_api_list_commands_verification.js#L10-L18)
separately from command acceptance and catalog effects. Check both
version arrays for find and serverStatus, every present command's
declared versions and the subset constraint for deprecated versions.

In the original two-shard run, strict movePrimary unexpectedly
succeeded and masked 42 subsequent steps. Three independent repeats
found the same acceptance and changed owner. On a further repeat the
router advertised empty version arrays for this command. The new
`strict_primary` history keeps an empty database on two eligible
shards. The ownership read is unconditional. The ordinary move to
the destination is valid under either ownership, as independently
tested for the same-destination controls. Recheck the final owner.
No observed value enters the request or expected result.

All 2,099 offline tests passed. MongoDB 8.0.38 passed 15/16 scheduled
histories and 228/230 steps in `api-exclusions`. The two failed steps
were strict acceptance (3) and changed ownership (4). Both failures
are retained. No subsequent step was lost. The separate public
getShardMap key uniqueness check disagreed. The metadata checks and
the independent range and chunk migrations passed.

**Replica administration and API exclusions** (`9bbb15e0fec32cf9`,
5,742 histories). Check a fresh configuration before initiation, role
and replication continuity after refused member commands, a blocked
two-index build before release and the UUID and contents of an empty
encrypted catalog. Strict API v1 now has checks for all 26 listed
commands, the bulkWrite release addition and 128/131 exclusions.
Write concern has 43/43 positive command cases and 104/107 exclusions.
Both outstanding sets are getAuditConfig, setAuditConfig and
logApplicationMessage. These Enterprise features lack a live fixture.
Command counts describe the presence of checks. A disagreement still
counts as a failure in the execution report.

Both hash seeds emitted 1,850 matching documents. All 2,102 offline
tests passed. MongoDB 8.0.38 passed 6/6 histories and 121/121 steps in
`replica-options` and 1/1 and 24/24 in `member-discovery`.

**Result-table paths and state-dependent replies** (`82cc9eca89a6890f`,
5,747 histories). Resolve all 138 manual result rows to 145 paths.
Separate both lock queues and both clocks, follow nested cursor arrays
and namespace keys, and attribute the config-shard cleanup fields on
the removeShard page to transitionToDedicatedConfigServer. Keep
intermediate, conditional, omission and required observations separate.
Require a nonempty granted and pending queue on the same resource. Also
check the two clocks after a majority write, zero orphan records after a
synchronous move, defragmentation details with the balancer stopped, and
a local sentinel left on the drained config shard. Require that sentinel
to block conversion and verify completion after its removal.

There are 137 paths required on at least one successful primary reply.
Two conversion modes remain conditional. Six initial sync attempt fields
still lack predicates. The counts refer only to selected result tables.
Both hash seeds agreed. All 2,110 offline tests passed. MongoDB 8.0.38
passed all 9 scheduled histories and 187 steps in `reply-fields`.

**Initial sync attempts** (`a61236b59163e59c`, 5,748 histories).
On a new nonvoting member check progress, explicit enablement, suppression
and invalid input during STARTUP2. Redirect a paused logical sync to the
eligible secondary. Require two completed attempts with the configured
sources in order, one failure, an OK result, a positive rollback ID,
a nonnegative int32 duration and nonnegative retry and outage counters.
Read every attempt field again before releasing the new member. Require
normal secondary status, no remaining initialSyncStatus and the copied
row. Only the joining member has test commands enabled.

The initial version incorrectly assumed zero network retries in every
attempt. MongoDB reported one on the second attempt. The public unit
test's zero counts describe simulated successful network operations.
Lines 5056–5129 of the same test show a successful attempt with retries.
The manual defines counts and durations without prescribing zero.
Preserve the original 11/15 step result on `286edfb482404803` as a
specification error. Freeze the counters on the first completed status
read and require exact equality on the next read.

All 2,115 offline tests and 16/16 MongoDB 8.0.38 steps passed on the
revised contract. Both seeds agreed. The 138 manual result rows have
143 required paths and two conditional conversion-mode paths. These
counts exclude results described only in prose. The additional
`initial-sync` selection brings the reference audit to 51 selections.

**Read concern on writes and in transactions** (`159382b8cf3fe4e1`,
5,758 histories). Exercise the 512 combinations in the release write
test across router and direct member, implicit and three global defaults,
four write commands, five levels outside transactions with or without a
session, and three levels at both the first and a later statement.
Read the affected key and rollback guard after each case. Separately
use an outside majority insert to check snapshot isolation on a single
replica and a router. Invalid initial read concern leaves no transaction.
A repeated concern can fail while leaving the transaction committable.

Both seeds agreed across 1,859 locked documents. All 2,119 offline tests
passed. MongoDB 8.0.38 passed all 18 scheduled histories and 1,504 steps
in `read-admission`. The global setting cases each ran in private
deployments. Observing provenance in profiler entries and logs is a
separate requirement.

**Concern provenance in the profiler** (`db9b47f447beafe7`,
5,772 histories, 1,860 locked documents). Encode the release defaults
table independently of the history generator. For each applicable
command and topology check all seven combinations of supplied,
inherited, tagged, overridden and reset concerns. Profiled commands
cover 168 of 455 entries. Other commands require server log evidence.
The write concern on `collMod` permits a named concern as well as a
number.

Both seeds agreed and 2,125 offline tests passed. The first run
exposed a visibility race and multiple subordinate operations for
`$out`. Wait for a causal majority read before measurement and apply
the published filter for an attributed entry. The corrected
`applied-concerns` run passed 28/28 scheduled histories and 525/525
steps on MongoDB 8.0.38, including an independent check on the shard
member for routed commands.

**Concern provenance in server logs** (`72b214447d7543d4`, 5,814
histories). Read effective write concern in a tagged operation's log
attributes for 21 more commands. Require a complete structured record,
matching command, comment, timeout, majority and provenance. Request
echoes are insufficient. Discard raw logs and generate account secrets
only on the disposable deployment. Check transaction outcomes and
restore log verbosity before disposal.

This covers the other 287 command, deployment and scenario combinations.
All 455 cases from the release table now have a measured command and
an observer. The three replica-only commands have seven combinations
each. The other 31 commands have fourteen each. Both seeds agreed,
2,128 offline tests passed and MongoDB 8.0.38 passed 112/112 scheduled
histories and 1,680/1,680 steps in `applied-concerns` after the
structured header check. These are defaults tests and do not imply
coverage of every concern option.

**Separate enabled auditing from Community availability**
(`a6d33883d880d0fd`, 5,815 ordinary histories, 1,865 locked documents).
Five [prerequisite programs](prerequisites.md) model the Enterprise
startup, runtime, role, event and restart requirements with 13 rules,
29 command calls and 13 external observations. They have a separate
canonical digest and no live credit. They include both strict v1 and
unsupported write concern predictions for the three audit commands.

Both exports agreed under independent seeds. All 2,137 offline tests
passed. MongoDB Community 8.0.38 passed 4/4 scheduled histories and
17/17 steps in `audit`. The build reported no add-on modules. All
three commands were absent from the catalog and rejected with
CommandNotFound. These errors give no evidence of enabled auditing,
filter behavior or role checks on an enabled server.

**Failed resharding across an election** (`e80209186bf0d73f`, 5,816
histories, 1,869 locked documents). The separate `reshard-recovery`
selection uses a single config shard with three voting members and an
owned router. Apply the release donor fault and recipient pause on the
original primary. Require the recipient to report a terminal abort
(341), then elect a different member before releasing the pause. Check
the original operation and a retry with its user identifier separately
for InternalError (1). Preserve the source UUID, shard key and documents.
Observe removal of the local donor and recipient records and the
absence of active coordinator state. A quiesced retry record is allowed.

Both seeds agreed and 2,142 offline tests passed. MongoDB 8.0.38 passed
1/1 private history and 43/43 steps. Cleanup happened automatically.
No metadata was inserted into the catalog by the fixture, and this run
gives no credit for the separate manual cleanup command. There are now
52 selections in a complete audit.

**Manual request after automatic recovery** (`b26da8700ef09c32`,
5,816 histories). Freeze six checks before and after an administrative
`cleanupReshardCollection` on the original namespace following the donor
failure and primary change. The second group depends only on the
preexisting source identity. It can run even if the command reply
violates the prediction. Update the command matrix to require this
positive case.

Both seeds agreed, 2,143 offline tests passed and MongoDB 8.0.38 passed
all 50 steps in `reshard-recovery`. The catalog, records and shard key
remained intact. This establishes command acceptance after recovery
and does not demonstrate that the command removed stranded metadata.
Of 158 active commands, 154 now require a success and a command error.
The remaining four have a process exit or an Enterprise prerequisite.

**Contract for retained resharding metadata** (`b6f4b9a3240e4341`,
5,816 scheduled programs and six prerequisite programs). Require
evidence of a different writable primary during a failed operation.
Bind the original UUID and the retained operation to the collection
and coordinator records. Resolve the temporary namespace from that
record. Reject an unrelated lookup, a quiesced retry result, an active
recovery or a fixture edit. Check removal and data preservation
independently of the command reply.

Both manifests agreed under independent seeds. All 2,145 offline tests
passed. The separate MongoDB 8.0.38 `audit` and `reshard-recovery`
reruns passed 17/17 and 50/50 steps respectively. Automatic cleanup
again preceded the manual command. No prerequisite program ran live.

**Retry after write concern timeout** (`6bd02d3cc702b7de`, 5,817
scheduled programs and 1,873 documents). The separate `retry-timeouts`
selection applies the release test to three voters. For each of eight
operations, pause both secondaries, confirm each has entered the pause
since activation and require five write concern timeouts on two
connections. Advance each client's last operation before the final
two attempts. Require identical prepare timestamps, a command error
alongside the timeout on repeated aborts and exactly one effect after
restoring replication. Each cycle ends with all-member confirmation
and a majority read.

Both seeds agreed. All 2,150 offline tests passed. MongoDB 8.0.38 passed
99/99 steps, including 40 timed attempts, in 131.131 seconds. The
manual labels code 64 WriteConcernTimeout. The release error table
and measured replies use WriteConcernFailed. The code is identical.
The suite brings required command-specific reply paths to 387/512
and the complete audit to 53 selections.

**Acknowledgment counters** (`ed648c42c13993c2`, 5,817 programs).
Use the pinned server status tests to specify wait counts, timeout
counts and the default-only timeout and unsatisfiable counts after
each insert. Require explicit and inherited provenance separately.
A negative count fails to parse. Confirm the seven other rows at
majority, including inserts with impossible or timed-out concerns.
Shorten oplog polling on the two private secondaries while preserving
the acknowledgment deadline.

Both manifests agreed and all 2,153 offline tests passed. MongoDB
8.0.38 passed 122/122 steps in 53.512 seconds. The previous selection
ran 99 steps in 131.131 seconds on the same host. These are single
test runs, with no performance guarantee.

**Large metadata results and Linux host summary** (`78248e4eede545a1`,
5,818 histories). Build 100 sparse indexes with 200,000-byte names.
Require a nonempty truncated scan, complete coverage without duplicates
in two smaller scans and no findings without strict v1. The compact
string term expands for BSON transmission. Require the declared
memory widths, Linux distribution and version, and OS-specific document.

Both seeds agreed, 2,157 offline tests passed and MongoDB 8.0.38 passed
48/48 diagnostic histories and 401/401 steps. The nine independent
published readings in that selection still disagreed. The release
matrix now requires 392 of 512 named command-specific reply paths.

**Connection-scoped hello negotiation** (`88050f282cd13263`, 5,822
histories and 1,875 documents). Negotiate both legacy spellings on
standalone and router. Require no capability flag until requested,
then true, the same connection ID across the switch to hello and the
appropriate writable-role key. On a four-member deployment observe
the error codes and terminology before and after negotiation on a
passive follower. Probe two fresh connections and recheck the first.
Read back the collection on both primary and follower.

Both seeds agreed. All 2,159 offline tests passed. MongoDB 8.0.38
passed 37/37 histories and 67/67 steps in `hello-fields` and 1/1 and
36/36 in `member-discovery`. Required release reply paths reached
394/512.

**Undefined write mode on an initialized primary** (`bc89c7d922927471`,
5,840 histories, 1,879 documents). Nine pairs distinguish a successful
majority acknowledgment from an unconfigured write mode. Check
the same records, indexes and outputs in both cases. Require code 79
and provenance inside a write concern error for the undefined mode.
On standalone keep the separate command rejection and unchanged state.
Restrict the new replay entries to the two exact replacement histories.

Both seeds agreed. All 2,162 offline tests passed. MongoDB 8.0.38
passed 19/19 histories and 88/88 steps in `named-concerns` and 22/22
and 213/213 in `write-concern-options`, including deployment setup.

**Custom acknowledgment modes** (`a4bd2ef38a3adbf6`, 5,840 histories
and 1,880 documents). Use a normal replica reconfiguration to give
two voters a shared region and one voter a separate region. Require
the new version and per-member tags. Check six default settings and
the corresponding insert outcomes, including number, string and
Boolean distinctions. Pause just the only voter in the second region.
Require numeric success, explicit and inherited timeouts and separate
readbacks from each follower. Restore replication and read all three
members after the final operation time.

Both seeds agreed. All 2,165 offline tests passed. MongoDB 8.0.38
passed 163/163 steps in 54.409 seconds in `retry-timeouts`.

**Write concern across two shards** (`0f432487997ea599`, 5,876
histories and 1,882 documents). Link both majority and undefined
modes to all eight replica and 18 sharded command cases in the two
published tables. Check the data and index catalogs on each owner.
Require an empty replacement destination and the actual merged sums
after their respective command errors. Distinguish one member error
from two combined errors. The driver allows stringified errors and
the release assigns code 79 to UnknownReplWriteConcern. An early
check incorrectly required an explicit number in the message.
The revised check requires an error identity for each owner,
rejecting duplicated owners, missing identities and conflicting codes.

Both seeds agreed. All 2,177 offline tests passed. MongoDB Community
8.0.38 passed 57/57 histories and 984/984 steps in `routed-concerns`
and 19/19 and 88/88 in `named-concerns`. Both additional routed
checks for `errInfo.writeConcern` disagreed. After a quota failure
with six background groups, the repeat under a limit of 4,096 tasks
peaked at 2,292. With quota-aware scheduling and a 2,048 limit the
peak was 1,312, with no process allocation failures.

The [recovery audit](validation/README.md#recovery-and-retry-timeouts)
accounts for all 5,817 programs of the earlier `ed648c42c13993c2`
revision, with 23 MongoDB selections and 30 private C selections.
Corrected the historical selection counts using the saved reports.
No MongoDB steps went unchecked. The 500 ms delay missed the
threshold by 253,046 ns. Reserve its verdict as a failure.

**Effective certificate privileges** (`c732562bde3ff5fb`, 5,888
histories and 1,883 documents). Give each private subject a single
read-only privilege. Test cluster status, universal find and the four
system bucket resource selectors on six separate deployments.
Inspect identity with and without privileges, apply each action across
two database names and two series names, reject an insert and repeat
a permitted command after logout. Match each registration exactly.

Both manifests agreed. An offline run caught a local import shadowing
the shared schedule checker. After removal all 2,181 offline tests
passed. MongoDB Community 8.0.38 passed `x509-resources` at 12/12
histories and 126/126 steps and `x509` at 15/15 and 110/110.
Required command-specific reply paths reached 397/512.

**Direct index creation and conflicting builders** (`d95102e29e7a7316`,
5,892 histories and 1,887 documents). Require implicit creation on
the first direct build. Verify the next and repeated builds and both
catalog representations. Exercise a single write conflict and a
successful intervening create on another socket. In the first run
the competing case reported two entries for one build. The generic
wait is a threshold and the release's hello test describes multiple
entries from one operation. Require a positive count at release of
a persistent pause and an identical count after collecting the build
reply. Retain exactly one entry for a finite one-shot activation.

Both seeds agreed. All 2,185 offline tests passed. MongoDB 8.0.38
passed 16/16 histories and 122/122 steps in `index-replies`. Both
new controlled cases passed. The full `failpoints` selection passed
15/16 histories and 97/99 steps. The ping took 499,964,901 ns and
the insert took 79,729,717 ns, short of the specified minimums.
All later steps ran. Required release reply paths reached 398/512.

**Aggregation command index and stage evidence** (`0b32f3e8cd7559d5`,
5,894 histories). For each of three data states predict the count,
distinct key set, grouped counts and sums on a collection and its
filtered view. Require the same key and sum pairs in inline map-reduce
on the collection. Exercise the program through raw requests and
simple C commands. Distinguish the three hosted search stages
described in prose from the 44 stages with a pipeline declaration.
Require both the typed reference line and the descriptive sentence
on one rule at a step using that stage. Leave the vector expression
rejection visible. The only remaining uncited page describes an
Atlas settings procedure.

Both seeds agreed. All 2,189 offline tests passed. MongoDB Community
8.0.38 passed 12/12 histories and 205/205 steps in `views`, 11/11
and 74/74 in `search-service` and 11/11 and 34/34 in `search-stages`.
The separate `view.single_accept` and `view.natural` checks still
disagreed. Search service checks use a local scripted peer.

**Command availability** (`e5ef601d0b53859a`, 5,894 histories and
1,895 documents). Record the environment list, Atlas tier notices,
more specific conditions and raw outcomes by profile on all 161
pages. Retain the literal includes for three missing .txt fragments
and resolve only the reviewed .rst counterparts. Check the endpoint
for each successful config server transition, including the router
used during donor recovery. Search uses a local service peer.
Community rejects the three auditing commands.

Both seeds agreed. All 2,195 offline tests passed. MongoDB 8.0.38
passed all 11 search histories (74 steps), four audit histories
(17 steps) and one donor recovery history (50 steps).

The [routed audit](validation/README.md#routed-write-concerns)
covers 5,876 programs on the earlier revision. Its default suite
reported 39 failures and eight unchecked steps. Independent repeats
on that revision passed 21/21 and 63/63 steps, including the missing
observations. Preserve the original result.

**Independent recovery observations** (`e5ef601d0b53859a`, unchanged
predicates). After a fully checked interim response at the second sync
source deadline, preserve the failure and inspect the primary on its own
connection. Report the poll count, elapsed time and final interim state.
After a response fails the commit counter check following a successful
retry on the replacement router, keep the six independent reads and
session cleanup. Require the frozen schedules for either continuation.
Never proceed from a broken socket, invalid frame or missing baseline.

Both seeds agreed. All 2,199 offline tests passed. The three focused
MongoDB 8.0.38 runs passed 21/21 synchronization steps and 63/63
recovery steps in each direction, including setup. Injected failures
test both continuations and the corresponding report checks.

**Reply conditions and observed presence** (`c5311f93932e1190`,
5,894 histories and 1,895 documents). Link all 27 conditional paths
and 29 omission checks in the release and manual tables to documented
rules and specific successful predicates. A further 64 descendants
point to a checked exclusion and receive no observation. Reconcile
the field and eligible parent counts only after successful responses.

Both seeds agreed. All 2,207 offline tests passed. MongoDB 8.0.38
passed 47/47 histories and 386/386 steps in `reply-conditions`, and
1/1 history and 36/36 steps in `member-discovery`. The auditor
reconciled 128 and three conditional checks. The estimate flag
appeared on 27/27 dataSize responses, the results discriminator on
10/10 exchange consumers and the implicit default flag on both shard
members. The eight observed lock queue entries lacked a conversion
target. No other conditional fields appeared. Three of nine
independent public checks matched. Preserve the disagreements on
lock reporting, snapshot history and last committed operation times.

**Replica sources and committed configuration versions**
(`ccc3a2d93ed37a4e`, 5,896 histories and 1,900 documents). Require a
positive int32 configuration version from the release reply declaration.
Exercise secondary selection in both directions, switch off cluster
chaining at the successor version and verify each node's view.
Use two fresh deployments to isolate an explicit request with
chaining disabled from a member-local override. The earlier combined
sequence failed at step 29, leaving the override untested.

Both seeds agreed. All 2,214 offline tests passed. On MongoDB 8.0.38
the two chaining deployments passed 90/91 steps including setup.
With the primary reachable and both overrides off, the final status
reported the requested secondary in both locations. Keep the primary
requirement from the manual. The separate override case passed.
Topology, initial synchronization, member discovery, retry timeouts
and resharding recovery passed all 336 steps.

The earlier [audit](validation/README.md#independent-observations)
covers all 53 selections on `098a56b71`. Every scheduled server step
had a verdict. The failed pool counter and successful focused repeat
are recorded separately.

**Forced stepdown and cursor continuity** (`e9ea0c1ac88c770c`,
5,899 histories, 3,298 rules and 1,905 documents). Bind the member,
socket, process and election across a forced stepdown with implicit
or explicit zero catch-up. On the secondary, check errors including
the topology version and verify the prefix with a secondary read.
Exercise the same stream before its first getMore and between two
getMore requests. Check an early unfreeze, the release topology
sequence, a greater election ID and the complete data after return.

Both seeds agreed and 2,221 offline tests passed. MongoDB 8.0.38
passed all 66 steps across three fresh sets with setup, 1,337/1,337
stream steps and 71/71 topology steps. The separate chaining replay
passed 90/91 steps. This time both status locations indicated no
source at the disabled request's final check. The earlier run saw
the requested secondary. Neither is the required primary. A single
sample cannot establish the eventual source.

**Monitor counts and event sites** (`e9ea0c1ac88c770c`).
Preserve separate evidence for server entries and client clears.
A counter-only mismatch requires all other recovery assertions to
pass. Report the starting and ending counts, the published wait
count and the final count only when applicable. Check those values
in the audit on both the successful and failed paths.

All 2,225 offline tests passed. MongoDB 8.0.38 and the public event
observer passed 24/24 histories and 195/195 steps in pool-faults,
37/37 histories and 76/76 steps in pool-events. Server entries
increased from zero by two for unlimited timeout and command error,
four for network error and timeout. All three wait counts were one.
The two final counts were zero and one respectively. Leave the
earlier failing cleanup observation in its original audit.

**Source reevaluation after disabling chaining**
(`b759a68c192aa9ad`, 5,899 histories and 3,299 rules).
Preserve the first single-sample status requirement. After a coherent
but wrong source, verify the configuration, parameter and another
replicated prefix before separately requiring convergence on the primary.
Require exactly this schedule and status class for continuation.
Incoherent replies, framing failures and lost connections stop the run.

Both hash seeds agreed. All 2,227 offline tests passed. MongoDB 8.0.38
passed 95/96 chaining steps. Step 29 reported no source. All five
subsequent checks passed, including convergence on the primary.
Forced stepdown passed 66/66 steps. Pool faults passed 194/195.
In `pool-recovery-hello-network-error-1`, the count increased from
zero to five with a four-entry control. The pool wait observed one
clear and the event and data checks passed. Retain this as a counter
failure alongside the preceding successful observation.

**Arithmetic promotion and decimal scale** (`c116a1273d6c0dc4`,
5,916 histories, 3,308 rules and 1,915 documents).
Exercise 32 input rows per operator across int32, int64, double and
Decimal128 in both orders. Verify promoted widths, stored exponents,
overflow, underflow, date offset rounding, operand errors and input
preservation. Repeat the mixed rows with a C driver batch size of
seven. Decimal operations use a private IEEE context.

Both seeds agreed and 2,233 offline tests passed. MongoDB 8.0.38
passed all 143 numeric steps in 37 histories and all 11 Decimal128
transport steps in three histories. Eight separate public precision
checks disagreed with the release on round and truncation limits.
The aggregate selection passed 1,952/1,977 steps in 417/440 histories.
All 25 failure locations also occur in the default audit on
`098a56b71`. None of the 50 secondary public checks in that
selection matched.

**Numeric equivalence, bounds and unique indexes**
(`8e986f908a460de7`, 5,925 histories, 3,315 rules and 1,921 documents).
Represent doubles exactly for comparison. Use a common numeric
bracket for integer widths, double and decimal. Keep query matching
with NaN separate from sort and expression order. Repeat the full
scalar selections under a natural hint and a named index. Check both
unique-index build failure and ordered write errors with readback.

Both seeds agreed and 2,239 offline tests passed. On MongoDB 8.0.38
`numeric-order` passed all 195 steps in nine histories including two
C driver histories. BSON values, Decimal128 storage, index conditions
and arithmetic passed 178, 11, 108 and 143 steps respectively. All
eight independent precision endpoint checks still differ from the
manual.

**Numeric groups, removable sums and independent checks**
(`8bde2ad6bc85cadc`, 5,957 histories, 3,327 rules and 1,934 documents).
Check ten groups of mixed BSON values, ordered identifiers, window
partitions, arrays, sums, averages, extrema and overflow. Compare
Decimal128 accumulator values and types and require the original
encoding on input readback. Run the same bounded frame after different
prefixes on the default plan and both explicitly verified engines.
Check the C cursor including getMore.

Both hash seeds agreed and 2,252 offline tests passed. MongoDB 8.0.38
passed 164/173 steps in 40/49 reduction histories. Eight failures
involve the frame with minimum long and minus one after a decimal
has left the window. The release test predicts a long in the short
integer sequence. That sequence and the prior double control passed.
Extending its type prediction to the prior decimal case failed with
a double under both engines and in raw and C results. Four of 21
independent public comparisons matched, all in that isolated decimal
case. The combined sequence also checks the earlier narrowing of
small longs. The ninth failure remains the classic singleton deviation.
Keep the disputed predictions and the four later rows visible.

All 81 window, 386 conditional reply, 99 failpoint and 153 maintenance
steps passed, with 3/12 additional public predictions matched. Each
failed reduction retained its independent input readback. The driver
can also verify the remaining decoded controls and reads after a failed
automatic compaction restart. The classifier now separates failpoint
connection probes from commands eligible for optional BSON fields.
This fixes the audit error on two expected disconnects at `f67e4b93f`.
That earlier run passed 53,051/53,092 default steps, with 38 failures
and three unchecked after a C restart. It is diagnostic only. The
report correction needs a fresh single-revision audit.

**Rounding and signed remainders** (`022b6ecbd95943e7`,
5,994 histories, 3,344 rules and 1,934 documents). Test integral
precision arguments across BSON widths, double fractions around
decimal boundaries, decimal quantization through 34 digits, directed
rounding and all 16 ordered numeric width pairs for remainder.
Verify individual errors and all independent final reads.

Both hash seeds agreed and all 2,261 offline tests passed.
MongoDB 8.0.38 passed 270/284 numeric steps in 62/74 histories,
11/11 decimal transport steps and 2,306/2,346 aggregate steps in
454/490 histories. Every step received a verdict. None of ten
independent precision boundary predictions matched, including
the two Decimal128 cases. Three of 65 independent aggregate
predictions matched.

The minimum int32 rounded to tens yielded positive 2147483646.
The int64 control for the same negative input passed. Both ceiling
and floor returned decimal NaN for both signs of decimal infinity.
These differences occurred through both raw and C cursors. Four zero
divisor cases with a decimal operand returned 5733415. Keep the
published integer and slot-based error codes under test. The release
does not directly assert the negative overflow or signed decimal
infinity outputs. Their rules identify the extrapolations.

**Field paths through arrays** (`07cd1d60c35fce10`, 6,008
histories, 3,356 rules and 1,939 documents). Separate the branches
of a query path from expression traversal. Exercise every numeric
field and array combination through depth four, position and field
ambiguity, null versus missing, patterns, indexed nested arrays and
very large numeric field names. Verify matching identifiers through
find, aggregation and C cursors. Preserve stored document shapes.

Both hash seeds agreed and 2,267 offline tests passed. MongoDB 8.0.38
passed all 227 steps in the 14 path histories. The reads, array
expressions, patterns and projection selections passed all 847 steps
in 78 histories. Two independent public pattern predictions still
disagree with the release.

**Array and compound sort keys** (`b531b46f65711048`, 6,035
histories, 3,366 rules and 1,950 documents). Preserve the array
position shared by a compound key. Include empty arrays, whole
subarrays, document prefixes, numeric positions, mixed directions,
filtered extremes, named hints and independent parallel arrays.
Check published sort orders offline and verify raw commands and C
cursor batches. The public ambiguity test for a numeric field
coinciding with an array offset specifies an index build error.
That case remains outside this sort contract.

All 2,273 offline tests passed. MongoDB 8.0.38 passed all 382 steps
in 27 sorting histories and 1,264 steps in the field-paths,
numeric-order, bson-values and reads selections.

**Nested field projection** (`f13422fd470af2b1`, 6,065 histories,
3,377 rules and 1,961 documents). Compile nested and dotted field
selections into a tree. Preserve arrays during recursive computation,
separate scalar omission from replacement and keep numeric field
names distinct from array offsets. Check conflict codes against
matching and empty inputs. Read the same inputs through an index,
C cursors, pipeline writes and findAndModify images.

The two seeded manifests matched. All 2,280 offline tests passed.
MongoDB 8.0.38 passed all 193 steps of 30 new histories and all 289
steps of projection, joins, bitwise and array-expressions. Aggregate
passed 499 of 535 histories and 2,823 of 2,863 steps. All 40 failures
were in earlier sampling, numeric, window, date or identifier cases.
Three of 65 independent public requirements matched there.

**Numeric write paths and index ambiguity** (`c325afda903dfe92`,
6,127 histories, 3,389 rules and 1,968 documents). Separate field
names from array offsets in dotted modifiers. Check null padding,
code 28 for a nonviable path, 16746 on a build or rejected
post-image, ordered insert effects, C errors and full index
validation. Keep the post-operation read independent of a failed
modified-count check for the exact frozen schedules.

Both seeded manifests matched and all 2,287 offline tests passed.
MongoDB 8.0.38 passed 411 of 421 write-path steps. Five raw and
five C updates that unset an already-null element reported one
modification. The unchanged-document interpretation predicts zero.
This includes initially null elements and repeated clears. All ten
final reads passed. Clearing a missing slot, removing a field
whose value is null and setting null on an already-null value had
the predicted counts. The published release tests establish no
exact modified count for the ambiguous case. Keep the discrepancy.

Catalog passed 1,339 of 1,344 steps, with the same five raw failures
and two of 18 independent public requirements matched. Index options,
index conditions and date updates passed all 268 steps.

**Evidence by command and C declaration.** Reconcile the public
inventory with the approved positions in each audited selection.
Require all scheduled copies of a position to pass. Preserve separate
outcome, profile, argument, result, event and public declaration
counts. The structural test recovers the planned command matrix and
keeps optional events, failed comparisons and unchecked steps out of
confirmed counts. All 39 focused tests passed. A published report
for the updated harness must still supply the live counts.

**Search definitions, numeric index keys and exact chunk bounds**
(`addf0bfd8f5595fd`, 6,134 histories, 3,393 rules, 1,972 documents).
Check typed index keys from published release vectors. Predict two
different signed medians, the exact catalog intervals, failure on
empty or stale bounds and the original range after merge. Forward
the complete manual search definition forms to the management peer
and check its scripted receipt. Keep hosted index execution separate.

Both seeded manifests matched and all 2,294 offline tests passed.
MongoDB 8.0.38 passed all 16 hashed-key, 84 search-service, 222
shard-field and 178 BSON value steps. It passed 312 of 313 range steps.
Only `place_chunks_hashed` step 8 still accepted find on a hashed
clearJumboFlag. The planned number of manual option rows supplied in
a successful command rose from 444 to 456 of 461. The others describe
two Enterprise audit options and three shutdown options requiring a
clean process exit.

**Query candidates and whole BSON operands**
(`0525cd11f530a8c3`, 6,154 histories, 3,408 rules, 1,981 documents).
Compare array, document, binary, time and endpoint operands in
queries. Check mixed membership, stored patterns and nullable paths.
Preserve old binary framing on OP_MSG and real C calls. Compute the
seven aggregation relations on 74 ordered pairs, including all BSON
ranks and absent operands. The release array fixture overwrites the
observed result when constructing its expected list. Use independent
rules and explicit identifier checks as described in the
[comparison profile](interface.md#comparing-compound-values).

Both seeded manifests matched. All 2,303 offline tests passed.
MongoDB 8.0.38 passed all 701 steps in the 20 new histories. Across
the new and seven related selections, all 2,155 scheduled steps
passed. The two independent public comparisons for regular expressions
in replacement expressions still failed on the string-only release.

**Replication source replies and measured lag**
(`bfe67b95ea54e749`, 6,155 histories, 3,422 rules, 1,984 documents).
Require exact codes and names on seven rejection cases, including a
voter selecting a newly readable nonvoter. Require the requested
address on a healthy selection. Check a stopped donor's applied
time, its peer's heartbeat view of that time and an eleven-second
minimum difference before predicting the warning. Require the
previous primary and verify replication after releasing the producer.

Both seeded manifests matched and all 2,309 offline tests passed.
MongoDB 8.0.38 passed 41 discovery, 18 initial sync, 21 voter sync
and 119 chaining steps. The independent primary echo requirement
failed. The topology test checks a local builder and the OP_MSG
error omits the host while returning NotSecondary and code 95.
That stronger presence check remains visible. In an earlier run the
disabled-chaining status identified the requested secondary. The
rerun identified the primary. Both lag-warning histories satisfied
the same timestamp and address checks. Keep the separate disabled
request discrepancy open.

**Transactional joins across shards**
(`dd5a809c28c50850`, 6,167 histories, 3,438 rules, 1,985 documents).
A snapshot join can enlist a second participant. Check the local
control, remote reads, an existing writer on either member, two
writers and an abort. Verify both committed collections, all resident
rows and exact commit categories. Require a nonempty participant
list on an internal aggregate while keeping the independent
conditional checks on direct single-owner requests.

The first direct setup lacked explicit read concern. The release
test for internal connections requires it. Bracket the rejected
find with successful local reads and preserve the original positive
participant predicate. The two manifests matched. All 2,317 offline
tests and 592 MongoDB 8.0.38 steps passed, including five C session
programs. Participant options, shard statistics, reply conditions
and shard transactions passed all 1,397 steps. The conditional reply
suite separately matched three of nine public requirements.

**Expressions in compound selectors**
(`b9a5dbf406d1e7ef`, 6,179 histories, 3,446 rules, 1,988 documents).
Apply top-level expression bindings through ordinary and nested
logical filters, including later cursor batches and write filters.
Distinguish boolean conversion from null fallback. Compare whole
field operands in the presence of ordinary query equality. Require
the same membership in four read commands. Check the rejection of
unsupported expression positions and the ordered write prefix before
a free variable error.

Both manifests matched. All 2,325 offline tests and 268 MongoDB 8.0.38
steps passed, including four C programs. At index one the update
and delete batches returned code 17276. Only the prefix was applied.
The compound comparisons, field paths and array sort suites passed
all 1,310 steps.

**Multikey equality joins**
(`c3fdef1de8506926`, 6,227 histories, 3,458 rules, 1,992 documents).
Distinguish the local key set from foreign candidates in dotted
paths, nested arrays and missing branches. Count each matched
identifier once. Check both index directions, mixed BSON, NaN,
explicit sort, getMore and correlated exclusion. Preserve the
release's index-specific null case outside the general evaluator.

Both manifest seeds agreed. All 2,331 offline tests and 541 MongoDB
8.0.38 steps passed, including 15 C programs. At `a.0.x` a local
null matched seven foreign rows without an index and five with
either index direction. Joins, expression selectors and transaction
lookup passed all 913 regression steps.

**Great-circle arcs and regions**
(`77d1d630e44227f0`, 6,242 histories, 3,468 rules, 1,998 documents).
Use an open hemisphere and a gnomonic projection to distinguish
proper crossings from containment. Check concave regions, excluded
holes, high-latitude arcs, longitude wrap, mixed collections and
multipart geometries. Compare scans, indexed reads, aggregations
and counts. Check rejected invalid rings and read both rows again.

Both manifest seeds matched. All 2,338 offline tests passed.
MongoDB 8.0.38 passed 545 new steps including seven C programs.
The region and proximity suites passed all 215 release steps.
The three existing manual predictions excluding GeoJSON points
from planar queries failed independently and remain visible.

**Shard admission and write concern**
(`30fb0adbcd115ad5`, 6,252 histories, 3,475 rules, 1,999 documents).
Convert a primary to a shard candidate. Check the two pre-admission
hello fields and both defaults. Retry after correcting the cluster or
the candidate. The five conflicts include identical acknowledgments
with different journaling requirements.

Both manifest seeds agreed. All 2,344 offline tests passed.
MongoDB 8.0.38 passed all 248 steps twice. Routed transactions
passed all 572 steps. Conditional replies passed all 386 release
steps and three of nine separate manual checks. Ownership passed
231 of 232 steps. The existing stopped-balancer disagreement
remains at step six of `owners_drain_paused`.

**Rule and operator evidence**
(contract `30fb0adbcd115ad5` unchanged).
Reconcile each scheduled rule occurrence by channel and profile.
Record the first missing position. Split the C examples from the
general API predicates. Count each rule once per private C program.
Join the public operator roles to passed raw and C positions.

On the archived command audit the independent recount identified
3,178 rules with credit everywhere, 101 with partial credit and 114
with none. All 3,393 were scheduled. There were 319 raw successes
and 318 required C event witnesses across 320 operator roles.
This recount leaves the published audit intact. All 2,351 offline
tests and 789 MongoDB 8.0.38 regression steps passed.

**Discrete percentiles and median inputs**
(`50c602788b15f300`, 6,373 histories, 3,486 rules, 2,007 documents).
Check discrete ranks, constant probability lists, scalar and nested
inputs, small mixed groups, special numbers, rolling frames, syntax
and selected diagnostics. Preserve order and repeated probabilities
across C cursor batches. Score the manual empty-window rule separately.

Both manifest seeds agreed. All 2,358 offline tests passed.
MongoDB 8.0.38 passed all 350 new steps, including 13 monitored
C programs. Both frames returned arrays of nulls, failing the two
independent predictions of scalar null. The original suite passed
60 of 65 steps. All five upper-endpoint disagreements for negative
or zero maxima remain, including the original C case.

**Percentiles across two shards**
(`07fe066705a093af`, 6,381 histories, 3,492 rules, 2,007 documents).
Check four disjoint ranges and four distributions against independent
global and per-group ranks. Require the exact contents of both owners
on either side of a rejected probability expression. Inspect all
continuations of the 25 groups in raw and monitored C cursors.

Both manifest seeds agreed. All 2,362 offline tests and 296 MongoDB
8.0.38 steps passed, including four C programs. The overlapping
samples returned 230 at the 90th percentile. Both one-sided samples
and the all-string sample passed. The partition and rank suites
passed all 490 release steps. Both independent scalar-null predictions
for percentile windows still disagreed.

**Commit progress on a waiting secondary**
(`39f81bd5fcaf0b7f`, 6,382 histories, 3,503 rules, 2,007 documents).
The new five-voter selection ran twice on Community 8.0.38.
Both runs passed 20/20. A held tailable read completed in
2.00 seconds against a 180-second limit after the committed
position advanced past the supplied timestamp. It preserved the
cursor, delivered the next document once on the following request
and rejected reuse after close. The second report also passed
independent reconciliation. Discovery, retry timeouts and
request metadata passed 309/309 primary steps in the repeat.
The separate discovery probe still disagrees. All 2,368 offline
checks passed.

**Rotation comments and explicit diagnostics**
(`9e3068d04c362dde`, 6,390 histories, 3,507 rules, 2,008 documents).
All 2,371 offline checks passed. Community 8.0.38 passed all
48 steps with diagnostic logging enabled. Each marker was preserved
in the rotation command record in the new file and in the correct
position in the global log. Untagged controls omitted the marker
even after a tagged find. The default rotation suite still passed
11/15 with four missing markers and no unexamined steps. Both log
reports reconciled independently. Settings passed 178/178 with
eight separate public disagreements. Command logging gives evidence
for the option under the explicit settings only.

**Positive short writes on stored files**
(`3948dbff157bddcf`, 6,410 histories, 3,509 rules, 2,008 documents).
All 2,373 offline tests passed. On Community 8.0.38 and libmongoc
2.6.1 the 20 block-copy histories passed 340/340 release steps.
All ten full destinations satisfied the public contract. Each of
the ten partial destinations missed exactly the remainder of one
read despite a successful return. Every fresh read recovered the
complete stored bytes. The existing I/O error suite passed 211/211.
The private peer still passed 4/7 with the same three public
failures. These losses occur at the caller's stream.

**A rejected GridFS chunk and the fate of prior writes**
(`9ade758e905f95d8`, 6,421 histories, 3,514 rules, 2,008 documents).
All 2,375 offline tests passed. The 11 new caller-file histories
passed 550/550 release steps on MongoDB 8.0.38 and libmongoc 2.6.1.
Nine full chunk failures caused one extra delete each. Eight lost
a nonempty prefix. A first-insert failure also sent a delete, though
the empty state agreed. Two close-time failures preserved the prefix
without a delete. These account for 5/22 matched public checks. All
error codes, source positions, control files and retries agreed.
Existing rejection controls passed 638/638 and the private peer
passed 4/7 with three unexpected deletes.

**Close and flush through stored GridFS files**
(`33187fbf8e7d303e`, 6,433 histories, 3,519 rules, 2,008 documents).
The 12 direct and buffered stream histories passed 572/572 release
steps on MongoDB 8.0.38 with libmongoc 2.6.1. The eight clean and
dirty successes returned one. Eight rejected saves returned zero
and left file error 121. None satisfied the public integer status
convention. Rejected pages remained dirty through the retry on
destruction. A rejected metadata save left one unlinked page.
The controls passed 440/440 stream and 537/537 file steps. The
private peer passed both pinned results and failed both public
requirements. All 2,377 offline checks passed.

**Full rule and operator audit.** The
[report](validation/README.md#rule-and-operator-evidence) for
`aa7bca89c` (`07fe066705a093af`) reconciles 54 selections and
6,381 histories. MongoDB passed 70,947/71,022 steps with no
unexamined tails. One of the 75 failures was the disabled-chaining
observation. A later primary-source check passed. The private driver
passed 626/680 programs, independent public checks 38/339 and
published examples 10/10. All 3,492 scheduled rules have a recorded
outcome. Of these, 3,376 have at least one passing use. All 320
operator roles have passing C evidence and 319 have passing raw
successes. The expression use of `$vectorSearch` is rejection only.
The report predates the five-voter commit transition, diagnostic
logging and additional GridFS histories above.

**Resuming an invalidated collection watch**
(`74736f6bf1f65244`, 6,447 histories, 3,525 rules, 2,011 documents).
All 2,380 offline checks passed. MongoDB 8.0.38 passed 237/237
focused steps and 1,570/1,570 in the containing stream suite.
An insert-only filter hid the catalog events and still returned
a closed empty batch with a usable final token. The old cursor
failed with code 43 and resumeAfter failed. StartAfter saw the
new document whether the name was recreated before or after the
watch. A second drop yielded a distinct terminal event.

**Expanded change streams across two databases**
(`2f53e3144f4be66e`, 6,453 histories, 3,533 rules, 2,012 documents).
The six cross-database cases and replica setup passed 170/170 on
Community 8.0.38. The containing suite passed 1,736/1,736 and all
2,383 offline checks passed. Source and target database watches
distinguished a source drop from a temporary create, index builds,
document copies and rename. Collection watches closed after the
respective terminal events. A rejected replacement preserved both
identities, both indexes and both streams.

**Forced replication over an isolated pair**
(`9132305d489a8ad7`, 6,454 histories, 3,542 rules, 2,013 documents).
All 2,389 offline tests passed. On three private MongoDB 8.0.38 voters
the release schedule passed 39/39 steps. Both sides lost contact, with
68 and 106 refused connections. Six reads over 10.012 seconds found
only the original document. After the explicit source request and
producer restart the single read at ten seconds found all three rows.
The independent manual prediction failed. Both followers then
confirmed the fourth row and the primary source after reconnection.
The five-voter commit case passed 20/20. Healthy chaining passed
119/119 in this run. The earlier transient source change on the healthy
set remains a separate observation.

**Automatic chaining with a local override**
(`3645240519ebc55c`, 6,455 histories, 3,545 rules, 2,013 documents).
All 2,391 offline tests passed. Both independent three-voter
deployments passed 81/81 MongoDB 8.0.38 steps in total. With only
member 2 allowed to chain, it selected member 1 without a source
request. The next write had three acknowledgments, both followers
read it, and the relay refused 58 and 137 connections in opposing
directions. The cluster setting stayed false on both sets. The
separate forced-source run again disagreed with the manual's
no-change reading.

**Retained copies in shard key analysis**
(`f0121b8efae087d2`, 6,463 histories, 3,550 rules, 2,013 documents).
All 2,395 offline tests passed. The three reference selections passed
727/727 reply steps, 87/87 command and C steps and 51/51 sampled
workload steps. Each of 24 sharded analyses matched the independently
predicted physical counts and frequencies. All 24 routed reads still
had exactly five documents. Both cases retaining three extra copies
on two donors required and received a note. This raises the positive
command-specific reply count to 401/512 while keeping the separate
omission check on an ordered population. The raw command now checks
descending frequencies with arbitrary tie order, coefficient type and omission.

**Window constraints through BSON and libmongoc**
(`a36bbb061ea3597c`, 6,725 histories, 3,557 rules, 2,017 documents).
All 2,399 offline tests passed. The operator suite passed all 1,048
MongoDB 8.0.38 steps across 131 pairs. Each of 32 window functions
had an independently named constraint. All 131 valid calculations,
rejections and final reads passed on both paths. Version-two libmongoc
errors carried the same codes as the corresponding command replies,
including the cases with multiple permitted release codes. Contextual
syntax occurrences are counted separately from these complete pairs.

**Group accumulator constraints**
(`7969aa86b259be9f`, 6,975 histories, 3,565 rules, 2,022 documents).
All 2,401 offline tests and all 2,048 steps in the operator selection
passed on MongoDB 8.0.38 and libmongoc 2.6.1. The 125 group pairs
cover all 23 accumulators. The 131 window pairs remain complete.
Group checks include raw arrays versus array expressions, distinct
initialization and accumulation failures, invalid sort and count
fields, the signed int64 ceiling for N and invalid quantile arguments.
With no prescribed numeric code the public rule still requires the
driver and command reply to agree within the observation.

**Expression grammar and values**
(`747f54e6905ab00a`, 7,155 histories, 3,579 rules, 2,041 documents).
All 2,404 offline tests and all 2,768 steps of the operator selection
passed on MongoDB 8.0.38 with libmongoc 2.6.1. The 90 new pairs cover
54 expression forms. Ten test only the single-operator document rule.
The remainder distinguish arity, object shape, operand types, scope,
date fields, numeric domains and set positions.

Draft `c9d2e7057e43c6a2` incorrectly extended the fixed argument-list
convention to `$toHashedIndexKey`. Empty and two-element arrays succeeded
on both paths. That left four missed rejections and four skipped
readbacks in the draft. The revised control uses the operator's input
expression syntax, two published array vectors and the same-value
invariant for a literal and an evaluated array. All three checks and the
separate single-operator rejection passed. The draft supplied no key
values.

**Expression input constraints and a timezone discrepancy**
(`202accb5d4946180`, 7,485 histories, 3,581 rules, 2,043 documents).
All 2,408 offline tests passed. The operator selection passed 4,084 of
4,088 live steps on MongoDB 8.0.38 with libmongoc 2.6.1. All independent
reads ran. Of 255 expression pairs, 253 passed on both paths. All 153
expression forms with a valid control have a passing pair, including
152 where every pair passed. The stage-only `$vectorSearch` entry
remains separately accounted for.

With an input ending in `Z`, `$dateFromString` returned success for
explicit `UTC` and `+00:00` on both paths. The manual prohibits both.
The `-05` and `Europe/Amsterdam` forms failed as required, with
ConversionFailure for the named region. Keep the four discrepant
observations visible. No later success cancels them.

**Update modifier rejection and command success**
(`c3d983aee16a3c27`, 7,605 histories, 3,595 rules, 2,053 documents).
All 2,410 offline tests passed. All 60 update pairs covering all
22 update roles passed on MongoDB 8.0.38 and libmongoc 2.6.1.
Each successful command envelope contained one indexed item error,
zero counts and no top-level failure. The raw C database call
returned true with the same constraints on the BSON result. Each
final read retained the valid control's changes. Tests distinguish
pop with a Boolean from pop with integer one and verify both
operators that accept `$each`. The full operator selection passed
4,564 of 4,568 steps. The four duplicate-timezone discrepancies
remained, with no blocked or unchecked steps.

**Query and projection constraints**
(`cf76ea4dc01be20e`, 7,759 histories, 3,608 rules, 2,058 documents).
All 2,412 offline tests passed. All 65 query and 12 projection pairs
passed on MongoDB 8.0.38 with libmongoc 2.6.1. This covers all 39 query
and three projection roles. Eight checks test selector-root placement.
For each of seven indexed cases on each path the audit requires a
separate successful index build before the control. All 630 additional
steps passed. The combined selection passed 5,194 of 5,198 steps,
retaining the four timezone discrepancies and every final read.

**Pipeline arguments, placement and writes**
(`4792802d1d5cb65c`, 7,985 histories, 3,625 rules, 2,070 documents).
All 2,414 offline tests passed. Of 113 paired controls and rejections
for 29 pipeline stages, 112 passed on both MongoDB 8.0.38 paths.
The manual requires a positive count for `$skip`. Both raw BSON and
libmongoc accepted zero. The zero `$limit` check got the required
error. Retain that distinction. Across all 761 pairs, 6,110 of 6,116
steps passed. The two skip observations and four duplicate-timezone
observations account for the six failures. Every final read ran,
including the checks on `$out` and `$merge` destinations.

**Diagnostic stages across three deployments**
(`4c94324cf8e94915`, 8,043 histories, 3,641 rules, 2,074 documents).
All 2,418 offline tests passed. The initial direct-member driver
cases incorrectly prohibited a read preference. The Single topology
rule and the raw mode in libmongoc require primaryPreferred in the
emitted command. Correct that predicate on direct replica connections
only. Verify omission from the API input and the other two deployments.
All 29 diagnostic pairs for 11 stages then passed. The full selection
passed 6,354 of 6,360 steps, with just the known timezone and skip
differences. This includes 244 new steps for commands and topology
initialization. No step was left unchecked.

**Complete run through the query and projection cases**
(`cf76ea4dc01be20e` at `992b22cc8`). All 7,759 histories and
3,608 rules had scheduled sites in 56 selections. MongoDB 8.0.38
passed 78,691 of 78,770 steps with no blocked, unchecked or unconfirmed
step. Private libmongoc programs passed 626 of 680. The independent
public checks matched 53 of 398 and all ten published examples matched.
Of the rules, 3,383 passed everywhere, 107 in part and 118 nowhere.
Relative to `7969aa86b259be9f`, four new duplicate-timezone mismatches
and two first-attempt C autoCompact failures appeared. The disabled
chaining check passed this time. One more independent lock queue check
matched. Retain the earlier contrary observations.

**Stream controls and cursor cleanup**
(`3bf708ee57d50e27`, 8,077 histories, 3,650 rules, 2,078 documents).
All 2,422 offline tests passed. The first run exposed a C harness
that encoded the close before the control returned. The corrected
runner validates and binds each reply before encoding a dependent
call. The command tests authorize either 6188500 or 50808 for a
non-document argument. The parser unit test alone was too narrow.
All 17 paired stream cases then passed on raw BSON and libmongoc.
All 170 additional steps ran, including the handle checks and final
reads. The operator suite passed 6,524 of 6,530 steps. The timezone
and skip discrepancies remain.

**Flagged rank fusion grammar**
(`9f9ad5db2b1bcdda`, 8,133 histories, 3,657 rules, 2,080 documents).
The first offline check detected extra entries in the existing fusion
suite. Keep its membership intact. Run the additional constraints
through the operator suite and the complete schedule. All 2,424
offline tests then passed. All 28 rank fusion pairs passed with both
flags enabled at FCV 8.0. This includes six checks under lookup and
union. All 280 added steps passed. The operator suite passed 6,804
of 6,810 steps with only the six previous differences and no blocked
or unchecked steps. The default feature gate remains separate.

**Zero skip and signed count boundaries**
(`4c3de755b6926d52`, 8,139 histories, 3,662 rules, 2,082 documents).
All 2,426 offline tests passed. The [release command test](https://github.com/mongodb/mongo/blob/r8.0.38/jstests/aggregation/sources/match/skip_with_limit.js#L130-L146)
requires success with zero skip and rejection with zero limit. Keep
the [manual](https://www.mongodb.com/docs/v8.0/reference/operator/aggregation/skip/)
rejection as an independent check on each zero control. MongoDB
8.0.38 and libmongoc 2.6.1 preserved all ordered rows for int32 zero
and for int64 zero followed by the largest allowed limit. All four
manual rejection checks failed. Separate negative and out-of-range
commands returned the required stage-specific errors. Of 6,834
required steps, 6,830 passed. The four duplicate-timezone differences
remain and all 190 required pipeline pairs passed. No failed public
check receives credit for a successful release check.

**Paired checks for every documented pipeline stage**
(`e7bbe477c4d2d5a4`, 8,161 histories, 3,666 rules, 2,082 documents).
All 2,428 offline tests passed. The 11 new search pairs passed all
110 steps. The isolated peer supplied the fixed hits, metadata and
index definition. The real MongoDB server and C driver had to match
the command, collection identity, remote requests and exact result.
Invalid requests required no remote call. This does not validate an
Atlas deployment or ranking algorithm.

All 201 pairs for the 47 pipeline stages passed their required checks.
Across all 849 operator pairs, 847 passed on both paths. The two
timezone differences account for all four failed steps in the 6,944
scheduled observations, including initialization. None was blocked
or left unchecked. Four independent manual zero skip checks differed
from the release. Of the 320 indexed roles, only the expression entry
for `$vectorSearch` lacks a paired positive use. The declaration
describes a stage. The expression rejection cannot establish success.

**Routed restarts across dropped collections**
(`aae972e58803e384`, 8,173 histories, 3,675 rules and 2,086 documents).
All 2,433 offline tests and 428 focused MongoDB steps passed, including
nine copies of the required setup histories. A draft assumed that a
two-document getMore must exhaust in the batch carrying invalidate.
That claim failed six times, leaving 50 steps unchecked. MongoDB's
release helper explicitly checks the following getMore with batches of
one. The 12 revised histories check that boundary and correlate a
two-document batch with the following reply. Require eventual closure
and stale-id rejection on both paths. Resume from a pre-drop event
across both shard keys and collations. Verify the second owner's event,
the drop and the invalidation with the original tokens and timestamps.

**C application compaction transitions**
(`de6ccf3be6674764`, 8,174 histories, 3,676 rules and 2,086 documents).
All 2,437 offline tests and 164 focused maintenance steps passed.
The new standalone application limits identical simple calls to
eleven and only repeats a fully checked ObjectIsBusy response.
Both transitions succeeded on their first call. The private
application branch with retries still needs a live exercise.
Keep the original first-attempt verdicts and classify a failure
as busy only after also checking its command event and error.
The separate manual check on unchanged settings failed again.

**Controlled busy transitions**
(`c4a5d62692464260`, 8,176 histories, 3,677 rules and 2,086 documents).
All 2,438 offline tests and 2,413 focused server fault steps passed.
Two forced refusals on restart led to three C calls. Ten on immediate
stop led to eleven. In both cases the test point's entry count rose
by exactly the configured number before disablement. Both follow-up
data and index checks passed. These two applications are separate
from the 272 programs linked to published unified tests. All 164
ordinary maintenance steps also passed. The independent public
check on unchanged settings still differed.

**Reply evidence and the full operator run**
At `aebc55b6d` the 56 selections covered 8,161 histories. Of 80,504
MongoDB steps, 80,381 passed, 91 failed and 32 remained unchecked.
The local session controls reused a UUID after refresh. Twelve failures
there left 24 later steps unchecked. An unexpected single-shard counter
increment after the multi-owner lookup left eight more. The replication
check with chaining disabled again reported no source. Private
libmongoc passed 626/680 programs, independent public requirements
matched 52/402 checks and all ten literal examples matched.

The report now distinguishes all 64 children of forbidden parents
from untested reply paths. The offline matrix verifies that only the
named predicate earns conditional or omission credit. It covers
command, generic and manual replies, including the four fields
required under a different condition. No child inherits a pass.
All 2,439 offline tests and 237 stream restart steps passed.

**Refresh of previously absent sessions**
(`fc4f1687c3f4c662`, 8,182 histories, 3,681 rules, 2,088 documents).
All 2,441 offline tests pass. Reserve a UUID solely for session
listing filters. In fresh replicas distinguish single, repeated, mixed
and empty refresh arrays from ending or killing a missing session.
Synchronize an independent marker after the command. Community 8.0.38
passes all 197 session-store steps, including the [release workload's](https://github.com/mongodb/mongo/blob/r8.0.38/jstests/noPassthrough/refresh_sessions_command.js#L54-L87)
prediction of one record for a refreshed ID. The [manual's no-effect rule](https://www.mongodb.com/docs/v8.0/reference/command/refreshSessions/)
fails all four independent checks for all-unknown inputs in the cache
and store. No unmatched-session claim is applied to a mixed set.
The focused operator suite passes 6,940 of 6,944 steps, including
all 12 affected raw and C listing controls. The four UTC date parsing
checks and four independent zero-skip checks still disagree. Check the
original shared deployment again in the full selection.

**Transaction decision after a sharded join**
(`71ffd0a7ed8d8cf1`, 8,182 histories, 3,682 rules, 2,088 documents).
All 2,442 offline tests and the 597 steps in `transaction-lookup`
pass. Preserve the immediate, strict checks across all six global
router commit categories. For each committed join add a separate
reading of the expected successful category and the participant
minimum, both relative to the initial counters. The [release workload](https://github.com/mongodb/mongo/blob/r8.0.38/jstests/sharding/txn_participant_adds_additional_participants.js#L8-L37)
checks just these fields at completion and mentions background work.
The prior extra initiation in an unrelated category remains unexplained.
On this exact schedule a fully decoded mismatch after the baseline
fails its step and permits further observations. The recovery token
comes from the join and the final reads require no later counters.
An invalid baseline still prevents dependent checks.

**Chunk and change stream sources**
(`88f0a31e722a8311`, 8,182 histories, 3,682 rules, 2,088 documents).
Seven chunk placement rules used the aggregation stage page in place of
the [split command](https://www.mongodb.com/docs/v8.0/reference/command/split/).
Correct those references and remove the unrelated stage citation from
the range selector rule. Reject this substitution even if the referenced
lines exist. All 20 source tests pass. The two seeded manifests agree
and 210 histories have new digests for the corrected authorities.
No request, expected value or rule obligation changed. Run the complete
reference selection on this freeze.

**Change streams before and after sharding**
(`22d47e5838ad38cc`, 8,192 histories, 3,692 rules, 2,091 documents).
All 2,448 offline tests pass. The [ten new watches](interface.md#change-streams-across-a-shard-key-transition)
pass all 571 steps on Community 8.0.38. Observe the change in document
key on an open collection or database cursor, then replay from a
pre-sharding token or timestamp. Check updates on both owners, boundary
inserts and the contents of both collections on each member. With two
routers require only the two unread events on the replacement cursor,
with and without an earlier read there. Prior access makes no assertion
about cache residency. Concurrent writes during the migration itself
remain outside these histories. In separate clusters the two-router
transaction suite passes all 250 steps and still disagrees with its
two independent published checks. Both focused audits reconcile.

**Command directory and the local exception**
(`9c045a73c1574926`, 8,205 histories, 3,697 rules, 2,095 documents).
All 2,454 offline tests and all 77 steps in `command-directory` pass.
Keep the general manual check separate from the [release descriptors](https://github.com/mongodb/mongo/blob/r8.0.38/jstests/core/list_commands.js#L4-L45).
Check sorted names, release API versions, protected commands and
retired names through raw BSON and C calls. Run the first-user
transition on new TLS standalones, replicas and routers. Only the
initialization and primary check address the router's config member.
The first compilation used the standalone C event on a direct replica
connection. The [pinned assembly rule](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/src/mongoc/mongoc-cmd.c#L765-L799)
requires primaryPreferred there. Check that field on both direct
replicas and its absence on standalones and discovered routers.
After extending TLS to a single router, the load-balanced pool suite
passes 315/318 steps. The same three cursor and event ordering
differences persist. Both reports reconcile with no unchecked steps.

**Full operator audit and backup contention**

The [frozen audit](validation/README.md#operator-constraints-and-conditional-replies)
of `26542939a` (`88f0a31e722a8311`) accounts for 8,182 histories,
3,682 rules and 56 selections. All 81,092 MongoDB steps received
a verdict. 81,015 passed and 77 failed. No rule was unscheduled.
Of 680 private C programs, 626 passed. The independent public checks
matched 51/406 and the published examples matched 10/10. The two
UTC cases account for both incomplete pairs among 849 operator
constraints. The transaction lookup counters and disabled chaining
passed in this run. Earlier intermittent failures remain recorded.

The later backup suite at `f4b03e202c7f51ae` (8,220 histories,
3,711 rules, 2,098 documents) passed all 2,460 offline tests and
225/230 MongoDB steps. All 230 were attempted. Both the raw and C
paths accepted a string under each spelling of the timeout, contrary
to the integer constraints. A prepared insert held a request with
a 250 ms acquisition limit past the ten-second observation window.
No command failure was observed in time. The code and ultimate
duration of the wait remain unknown. Cleanup completed without a
shutdown failure. The independent worker checks passed on both
commit and abort. Both cluster histories passed, including the counts
for each shard and the blocked and released writes to each range.
See the [initial diagnostics](validation/README.md#backup-diagnostics)
for the superseded reply shape and the separate acknowledgment issue.

**Per-connection compression and exhaust replies**
(`7ce09f28961dca2e`, 8,621 histories, 3,716 rules, 2,100 documents).
All 2,467 offline tests and 5,104 live steps in 417 MongoDB histories
passed. The eight server sets and sixteen ordered client offers have
128 direct wire cases and 256 C cases split across the two handshake
forms. Six earlier C configuration histories remain. Twelve plain
and twelve verified TLS pairs changed offers across a reconnect.
Each of the three compressed exhaust histories recorded two client
requests and three pushed replies, including a final explicit request
with the exhausted handle. The release requirement for successful
Snappy exhaust batches passed. The public protocol permits plain
replies and early return of control. This result does not establish
compression of other opcodes or encrypted C frame observation.

**Date input layouts and rejection boundaries**
(`1793430b3e5cb7b1`, 8,698 histories, 3,740 rules, 2,102 documents).
All 2,475 offline tests passed. The parser cases cover every input
specifier in the pinned manual. The new suite passed 57/63 live
steps. The release's zero-based ordinal examples passed. The separate
one-based public interpretation failed. MongoDB rejected both
`%U` and `%w` with 18536, together and in isolation. On the incomplete
date a control without either field used the fallback. The corresponding
C calls also disagreed for the two fields and their combination.
No reply or data predicate was dropped.

The operator suite passed 7,146/7,152 steps. Of 26 additional raw and
C rejection pairs, only the three-digit year in a complete calendar
date succeeded where a rejection was required. The padded control
and both malformed year-only release examples passed. The four
previous redundant-zone differences and four independent public
differences remain. The older date forms suite passed 82/84 with
the same two unsigned ObjectId issues as before.

**Private C call and peer attribution**

The specification stayed at `1793430b3e5cb7b1`. All 2,481
offline tests passed. All 30 private
selections completed. A separate audit verified 626/680 passing
programs. Of 4,537 planned calls, 4,325 matched, including 23
checked before the first failure. There were 44 individual call
mismatches and 113 later calls without a verdict. In ten other
programs the peer detected two handshake differences, two invalid
requests and six additional requests. Their 55 calls stay
unattributed. No failed program gained credit for a declaration or
a rule. See [the call counts](validation/README.md#reading-private-driver-calls).

**Checks after a private C call failure**

On the same specification, all 2,487 offline tests passed. The second
private audit (harness `638aaaa3da05015d`) retained all 54 failed
programs and confirmed 22 later calls. Four warning differences left
valid URI handles. Six differences in application metadata and GridFS
matched the corresponding release conditions. The guarded null accept
still allowed destruction of the listener.

There were 4,347 matching calls, 44 individual discrepancies, 91
calls blocked by 32 missing URI handles and 55 unattributed calls in
ten programs with peer failures. All 4,537 calls are accounted for.
Every continuation reused the original observation and the subsequent
public predicates. The 626 passing programs alone received credit.

**Multi-level positional updates**

At `b3c557e7c455f752` there are 8,930 histories, 3,751 rules
and 2,103 documents. Two hash seeds generated identical manifests.
All 2,497 offline tests passed. The new array suite passed all 692
MongoDB steps in 116 raw histories and 116 C histories. The
[filtered update model](interface.md#updates-through-arrays)
expands selected paths in the preimage. It checks overlapping and
disjoint predicates, original and new images, upserts and generated
times. Nested comparisons distinguish BSON booleans from integers.
The six date parsing differences in the operator suite persisted,
with 7,146/7,152 steps passing and no unchecked steps in either suite.

**Invalid array filter combinations**

At `69b27b927efd9565` there are 9,026 histories, 3,764 rules
and 2,104 documents. All 2,502 offline tests passed. A second
hash seed reproduced the manifest. All 48 new control and rejection
pairs passed on raw commands and libmongoc. Each pair includes a
readback. Of the new raw rejection steps, 22 are indexed write errors
and 26 are command failures. Two cases have an incorrect outer
container type in the option inventory. A malformed element is an
independent violation of the release array declaration.

The full operator suite passed 7,530/7,536 steps. It retained all six
date parsing discrepancies and all four failed independent public
requirements. There were no blocked or unchecked MongoDB steps.

**String search and replacement boundaries**

At `ae999add8eb83048` the contract has 9,180 histories, 3,770
rules and 2,106 documents. Two hash seeds produced the same
manifest. All 2,509 offline tests passed. The replacement and
transformation suite passed 138/138 steps, including all 64 field
states, empty searches on ASCII, overlapping matches and embedded
null characters. All 62 new operator pairs passed on both paths.
The full operator suite passed 8,026/8,032 with the six previously
reported date parsing differences.

The text unit suite passed 163/169 steps. For the empty needle and
`abc` with a start at the end, or a zero-width interval at one or
zero, the byte checks passed. The code point checks returned -1
where the extension from the release examples required 3, 1 and 0.
These six raw and C failures concern an inferred boundary. The
release examples on a wholly empty string and an interior start
still passed. Readbacks were checked even on the failed searches.
All 18 independent public checks across the suites disagreed.

An earlier combined endpoint case left one C read unexamined.
Separating the positions and allowing only a complete, independent
read of the original rows on the fixed client schedules left no
blocked or unchecked steps.

**Reference run with private call attribution**

The [audit](validation/README.md#private-calls-and-server-verdicts)
is frozen at `74d9a0ca7` (`1793430b3e5cb7b1`). All 56 selections
are accounted for. Of 87,170 MongoDB steps, 87,080 passed. There
were no blocked, unchecked or unconfirmed steps. The 54 failed
private programs include 44 individual call discrepancies and
ten peer failures. The call accounting in that archive precedes
the controlled post-failure checks in `1d773d4fd`. The positional
and string extensions have separate focused results above.

**Database roles and permission changes**

At `8f2f29ba2860ac12`, all 2,516 offline tests passed. The
contract has 9,194 histories, 3,782 rules and 2,109 documents.
Two hash seeds produced the same manifest. The five built-in role
queries and nine authenticated programs passed 372/372 steps
including replica setup. Checks include the exact release grants for
`read`, the selected grants for four other roles, two unions, no
roles, ordinary data, index and system collection access and a
separate database. The administrator changed membership six times
without reopening either application client.

The focused `roles` selection was reusing the search-service client
list. Keep the lists separate. Both were already in the full run.
The corrected role and unchanged search-service suites passed
92/92 and 84/84 steps respectively.

**Permissions on open cursors**

The initial contract `7d58d42c11ec573e` required just direct
roles on the initial connection. Eight of 275 steps failed at that
point and 179 subsequent steps were unchecked. No credential or
account response was exported. The connection status example
requires the assigned role to appear and does not constrain every
other role. The inheritance rule and expanded user metadata
provide a second reading of the current roles.

At `ffd4c209193a0728`, all 2,522 offline tests passed. The
manifest has 9,202 histories, 3,789 rules and 2,111 documents.
Two hash seeds reproduced the same manifest. Both edges of each
edit check the direct and inherited sets and the user identifiers
through an independent administrator. The eight cursor programs
passed 307/307 steps with setup. Where the sets differed, the
expanded prediction passed and the direct-only prediction failed
in all 13 comparisons against the same responses.

Revoking membership, removing a parent, withdrawing the action
or moving it to a different resource each denied continuation
with code 13. A regrant, restored edge, separate role or unrelated
revocation preserved it. The other owner continued in every case.
The session-access suite passed 487/487 steps with its six prior
independent disagreements. Built-in roles passed 372/372 steps.
No MongoDB step was blocked or unchecked.

The new monitored command `revokePrivilegesFromRole` extends
`client.monitor`, which is shared by thousands of histories.
Regenerating the per-history digests includes that scope change
even in histories whose requests have not changed.

**Bit masks and legacy binary**

At `3d1e7e1885dbf4ca` the decoded interpretation passed 400/480
bitwise steps. The first binary mismatch in each of eight histories
left 72 later steps unchecked. The public bit-test example begins
the old binary data with its length. The libbson writer includes
these four bytes and its accessor skips them. Specify both readings
of the bit string and test the same fields, masks and identifiers.

At `9ab2974bea31d30c` all 2,528 offline tests passed and two
hash seeds reproduced the same manifest. There are 9,404 histories,
3,797 rules and 2,112 documents. The bitwise suite passed all
544 steps. The independent decoded prediction passed 40/120
comparisons, exactly where both predictions agreed. The remaining
80 disagreed. All steps now have verdicts.

The suite covers zero and empty masks, terminal array members,
mixed element tests, Decimal128 boundaries, sparse positions
through the signed int32 maximum, integers and binary subtypes
zero to four. The 72 added raw and C rejection pairs passed.
The operator suite passed 8,602/8,608 steps. It retained all six
date mismatches and four failed independent public checks.

**Trace comparison results to their sources**

The host [index](validation/README.md#reading-the-comparison-index)
reads an immutable commit and a reconciled audit. Reproduced the
`74d9a0ca7` result under two Python hash seeds in both output
formats. All 351 source and review links resolve to the correct
entries in that commit. The 90 step failures and 54 program failures
group into 35 review topics. Of 407 independent checks, 49 matched
alongside the step, 350 had only the primary step pass, four matched only
the independent clause and four matched neither. Eight index tests
passed on the host and in the container.

**Replicated settings and persistence**

Added a controlled election and a separate two-restart experiment
for [global defaults](interface.md#global-concern-defaults).
Only the complete preceding revision may appear in a follower wait.
A separate read after convergence cannot fall back. The original
primary and the other secondary must both reject later changes.
A flush precedes each restart. Omitted and explicit concerns have
different effects on acknowledged inserts after recovery.

The first offline run caught missing command-line registration and
a mismatch in the expected voter selection. Fixed both before any
live verdict. Two hash seeds reproduced `cca3d0dd80588021`, with
9,406 histories, 3,803 rules and 2,115 source documents. All 2,542
offline checks passed. The propagation suite passed 97/97 steps,
the earlier defaults suite 72/72, and the overlapping voter suite
291/291. The manual omission prediction failed on all six initial
three-member reads and on the five single-member checks. The voter
suite repeats those same six comparisons.

**Router propagation and rejection codes**

At `9e7e94bfac8468e9` all 2,547 offline tests passed. Two hash
seeds reproduced 9,412 histories, 3,814 rules and 2,116 documents.
The [endpoint suite](interface.md#routing-and-rejection) passed
145/145 steps. It distinguishes a standalone, a replica set,
a configuration primary, a data shard and two routers. It also
exercises 12 invalid inputs over raw OP_MSG and the C driver,
checking both read paths after each rejection.

The propagation, original defaults and concern rejection suites
passed 97/97, 72/72 and 437/437 steps. Their separate public
predictions matched 0/6, 0/5 and 0/5. All steps had verdicts.
The two router processes were fresh for the refresh
history. Its two-minute waits stay outside the fast selection.

**Full reference run through role membership**

The [report](validation/README.md#role-membership-and-outstanding-comparisons)
for `ddb8946b9` reconciles 56 selections, 9,202 distinct histories
and 3,789 scheduled rules. Of 89,511 MongoDB steps, 89,414 passed
and all were checked. The 97 failures preserve every earlier failed
position plus six code point searches and one immediate sync source
observation. The private driver passed 626/680 programs. Of 420
independent public checks, 52 matched. All ten literal examples
passed. The [index](validation/findings.md) accounts for all
failures in 37 topics. Reproduced both output formats under two
hash seeds and checked all 356 links against that commit.

**Collated distinct values**

The [comparison classes](interface.md#collation) permit only a
spelling that survived the filter. Require one value per class in
any order. Check explicit, inherited and simple comparisons before
and after index construction. Include a missing collection, arrays,
duplicates, missing fields, null, mixed types and accent differences.
The C command uses a separate options document.

At `c2e40b485b24b63d`, two hash seeds reproduced 9,422 histories
with 3,817 rules and 2,116 documents. All 2,554 offline tests passed.
The collation suite passed 342/342 MongoDB steps, including the
266 added raw and C positions.

**Aggregation comparison context**

At `b64f7b853e725e0d`, two hash seeds reproduced 9,434
histories with 3,824 rules and 2,117 documents. All 2,562
offline tests passed. The [collation suite](interface.md#collated-projections)
passed 398/398 MongoDB steps. The 56 new raw and C positions cover
collection defaults and overrides, equality, numeric ordering,
literal strings, array membership, set operations, scoped variables
and conditionals. The string suite passed 138/138. Its eight
independent comparisons disagreed as before. The operator suite
passed 8,602/8,608. All six differences remain on the date parsing
cases. Its four independent checks disagreed. All steps were checked.

**Binary conversion formats and target validation**

At `3d911dae31db1cdd`, two hash seeds reproduced 9,496
histories with 3,839 rules and 2,119 sources. All 2,567 offline
tests passed. MongoDB 8.0.38 passed 170/170 [binary steps](interface.md#binary-conversions).
Nine independent checks disagreed, including the exhaustive format
list and preservation of user-defined subtypes. The operator suite
passed 8,754/8,760 steps. All 19 new raw and C pairs passed their
control, rejection and readback obligations. The six existing date
parsing differences and four independent disagreements remain.
Both reports accounted for every scheduled step.

**Read isolation during pauses in replication**

At `ca152bf73c75ee7f`, two hash seeds reproduced 9,499
histories with 3,855 rules and 2,122 documents. All 2,573 offline
tests passed. All 144 new [read isolation steps](interface.md#read-isolation-during-replication-lag)
passed, including 21 required deadline errors. The combined
`sync-chaining` run passed 286/287 steps. The disabled request
was followed by a status with no source, then the receiver
converged to the primary after another write. Retain the first
failure. There were no blocked or unchecked steps.

**C session clocks during a replication pause**

Two monitored libmongoc programs use separate sessions for setup,
measurement and final verification. Check operation times, inherited and
explicit read levels, four causal cursor errors, noncausal visibility
and the committed result after the pause. In the first pass the
specification expected a 32-bit write timeout. The pinned C serializer
requires a 64-bit timeout and 32-bit numeric acknowledgment count.
A rejecting test now checks both types. All 58 calls passed on the
corrected revision, including the 50 previously unchecked calls.

Both builds of `eb125b3a22e1de71` reproduced 9,501 histories from
3,860 rules and 2,122 source documents. All 2,579 offline tests and
361 MongoDB steps passed across 16 histories in `sync-chaining`,
including setup. The independent report check found no missing verdicts.

**Read-only commits and router defaults during a pause**

Two three-member histories separate a successful read-only find from
the subsequent commitment deadline. The initial revision required a
top-level error. The convenient transaction specification explicitly
permits code 50 either there or inside writeConcernError. Check the two
distinct replies, reject mixed errors and code 64, and repeat with a
new transaction after replication. All 18 previously unchecked recovery
steps now have passing verdicts.

A fresh router and three-member config shard exercise the same causal
floor with four read commands and direct primary counters. At
`af1de146dcda772b` both builds agreed on 9,504 histories with 3,869
rules and 2,122 source documents. All 2,586 offline tests passed.
Reconciliation confirmed 413/413 steps for `sync-chaining`, 63/63
for `routed-lag`, 163/163 for `retry-timeouts` and 50/50 for
`reshard-recovery`.

**Empty Unicode matches, last-chunk removal and nested commit deadlines**

Both builds reproduced `0e943057532093de` with 9,511 histories,
3,883 rules and 2,122 source documents. All 2,594 offline tests passed.
The C driver passed all 48 calls and all peer exchanges in 12 commit
programs. Each nested deadline stopped further retries, including after
a commit retry and after a transaction restart.

MongoDB passed 142/144 string steps. Both paths disagreed with the
code-point prediction for an empty replacement search. Both matched
the independent byte-count and offset prediction on every input.
Stored text was unchanged. Of ten independent string checks, two
matched. No intermediate replacement text crossed the wire.

MongoDB passed 224/226 owner-change steps. With the balancer off, the
initially empty donor and the manually evacuated small donor both
reported completion. The two manual checks still fail. Every diagnostic
postcondition passed, including the final data read. The forced jumbo
migration matched the 8.0.38 removal test. The contrary membership
requirement from the manual failed on that listing. The jumbo regression
suite passed 297/297 primary steps, with three independent differences.
No MongoDB step or private C call lacked a verdict.

**Infinity and NaN in aggregation conversions**

Two builds of `334a4ec9a11d0275` recovered 9,603 histories and 3,891
rules from 2,122 source documents. All 2,599 offline tests passed.
The 42 new raw and C pairs cover three rejected targets, two expression
forms and seven floating point values, with a valid control and final
readback per program. Every new step passed. Reconciliation confirmed
9,090/9,096 steps in the operator selection. The six failures concern
three earlier date string conditions. The suite contains 1,118 paired
conditions. None of its four independent public checks matched.

All 176 conversion steps passed. The two new fallback predictions for
a narrow reading of base-ten inputs disagreed with release spellings
in both the C cursor and raw projection. No independent comparison
matched in six attempts. The string regression run passed 142/144
steps and both byte-boundary predictions matched among ten independent
checks. No step in any of the three selections lacked a verdict.

**C calls during a private peer rejection**

On contract `334a4ec9a11d0275`, all 2,606 offline tests passed.
Independent reconciliation found 210 matches, one failed metadata
call and ten calls interrupted by a rejected exchange in five private
selections. All 221 calls have a disposition. Of the 55 calls without
a verdict in the earlier audit, 45 matched their exact expectations.
The remaining ten receive no passing credit. The GridFS removal
records both the malformed request body from the client and a rejected
reconnect at one call position. Both surrounding calls passed.
In total 35/46 private programs passed. All 176 MongoDB conversion
steps passed with six independent public differences.

The report checker replays the permitted API names and call order
against the frozen programs. It checks the rejected exchange against
the active call even after sorting report fields for storage. Changing
the call position, completed prefix or claimed verdict fails the
offline checks.

**Qualified role references**

Two builds of `8e684655320c551d` agreed on 9,605 histories with 3,906
rules and 2,122 documents. The first selection exposed a missing CLI
registration. After registering it all 2,611 offline tests passed.
Independent audit confirmed 176/176 steps with qualified roles and
307/307 steps in the cursor regression suite. No step lacked a verdict.

The same role name in two databases provided different rows. The
user kept access while at least one grant path survived. Removing
one role and clearing a database both removed cross-database references.
Recreating the role alone left those references absent. The final cache
flush preserved the current permissions. On every one of 16 connection
checks in this run and 13 in the cursor suite the expanded role set
matched. The separate direct-assignment predictions all failed.

**User cache propagation across two routers**

Two builds of `36e89ac9490c986f` recovered 9,606 histories with 3,912
rules from 2,125 documents. All 2,616 offline tests passed. Independent
audit confirmed all 125 steps in the router selection. Eight changes
tested adding and revoking a cluster action and removing and restoring
the reader's role. The writing router reflected all changes immediately.
On the second router the four explicit flushes and four scheduled
refreshes met their respective requirements. Each change had a second
check on both routers. Only an exact match of the previous state
permitted another read in the fifteen-second window.

The command directory passed 77/77 steps and the qualified role suite
passed 176/176. The 16 separate direct-assignment predictions still
differed from connection status. There were no unexamined steps.

**Execution evidence for published assertion sites**

On `36e89ac9490c986f` every required name in the assertion and control
inventories resolved to a scheduled program. The completed schedule
will supply verdicts for these 1,597 distinct histories. Specific
server installation, observer and helper references take priority
over the case's primary history. A separate encryption control gives
no credit to a gated assertion.

All 2,623 offline tests passed. The focused audit reconciled 315/318
load-balanced pool steps, 6/7 authentication-monitoring steps and 8/11
private metadata programs. The 43 published cases with all witnesses
in those selections have 547 matched assertions, nine differences and
one explicit ignore. The differences identify two checkout counts,
two event groups and five event positions. Four cases remain failed.
The other field, outcome and cleanup predicates passed before a
difference was attributed. Three failures in the wider metadata
programs remain independent of the mapped published handshake case.

**Finite precision and conversion failures**
(`88475b20f3baa138`, 9,686 histories, 3,922 rules and 2,126 source documents).

Model one-step rounding to normal binary64 from integer, date and
decimal ratios, fifteen-digit decimal conversion of finite nonzero
doubles and the range and syntax checks for bounded exponent text.
The release's two examples of precision loss both discard a low digit.
Compare nearest-even and toward-zero interpretations independently
for positive and negative ties, digits above halfway and carries.

All 2,628 offline tests passed. MongoDB 8.0.38 matched 236/248 conversion
steps. The 12 differences all concern discarded decimal text digits.
The same responses matched all 12 toward-zero predictions, including
the named, numeric and shorthand targets. Four double-to-int range
checks and two special text checks still differed. All final reads passed. The
operator selection matched 9,314/9,320 steps, including all 28 new
paired constraints on both paths. Six prior date checks differed, as
did four independent comparisons. No step remained unchecked.

**Automatic partition widths and member order**
(`41dd93b50653fe84`, 9,710 histories, 3,934 rules and 2,128 source documents).

For automatic buckets compute the initial width, absorb tied runs
and give the last requested group the remaining rows. Keep whole
BSON values for boundaries. Check decimal prices, ordered document
keys, missing years and explicit nulls. Restore the incoming order
for six order-sensitive accumulators after selecting members.

All 2,633 offline tests passed. The standalone selections matched
158/158 bucket steps and 112/112 scripting steps. Both the raw and
C path matched whole-array comparison. The other reading of the
manual's reference to sorting, ranking arrays by their minimum
elements, differed twice. Two independent scripting comparisons
also differed. All four histories retained their final read checks.

**Preferred series and automatic boundaries**
(`50716d7e110ee209`, 9,778 histories, 3,944 rules and 2,132 documents).

Calculate all 13 series. Check the nominal preferred values, wrapping
across decades, absorption below a new boundary, zeros, infinities,
binary width changes, int64 counts and one published subnormal case.
The four manual examples now use the same computation as new inputs.

All 2,640 offline tests passed. MongoDB matched 346/366 bucket steps.
Ten requests each differed on the wire and C paths, involving R40,
R80, E6, E12, E24 and E192. The two alternate array probes also
differed. Every step was checked. All four new error pairs passed
on both paths with exact command codes. The operator selection
matched 9,346/9,352 steps. Six prior date steps and four independent
comparisons differed there. The release tests for preferred numbers
describe adjacent members but do not enumerate every nominal value.

**Independent preferred series formulas**
(`982fcf8ece0a53e9`, 9,778 histories, 3,947 rules and 2,132 documents).

Calculate rounded geometric progressions using only integer powers.
Check this reading on the same response whenever the intervals or
counts differ from the nominal series prediction. The two readings
produce distinct predictions on 15 pipelines on both the wire and C
paths. Both compare all endpoints and counts.

All 2,641 offline tests passed. MongoDB again matched 346/366 bucket
steps. None of the 30 geometric comparisons or two separate array
comparisons matched the whole cursor. Changing the nominal series to
the rounded roots does not explain those differences. The conversion
regression matched 236/248 steps and 12/18 independent comparisons.
Both selections have a verdict for every step.

**Option controls by manual path**
(contract `982fcf8ece0a53e9`, harness `ef4ce663440f40a5`).

The 461 manual option cells denote 460 distinct command paths. The
two createUser.digestPassword lines refer to one option. Among the
scheduled paths, 455 have a successful envelope, 308 occur in a
documented form on a failed command and 15 have an explicit type
rejection. These sets overlap. Of 54 same-history controlled pairs,
two change the type and 52 change a value within the documented
form. The evidence requires the same other inputs, including BSON
order and widths. It records no pair verdict until both steps have
passed every scheduled copy. It cannot infer the cause from an
occurrence on a rejected request.

All 2,647 offline tests passed. The two selections with explicit type
pairs matched 81/81 profiling steps and 145/145 default-admission
steps. Nine independent profiling requirements differed. The two
type-pair paths are profile.filter and getDefaultRWConcern.inMemory.

**Read command option types**
(`52182086275f5edc`, 9,876 histories, 3,955 rules, 2,132 documents).
The 49 listed options on find, aggregate, count and distinct each
have a wire and monitored C history. Of these options, 45 have an
isolated BSON type rejection and four accept two distinct comment
types. Both writing aggregation controls also check destination
contents before and after the valid command. The offline gate passed
2,651 tests. All 98 histories and 400 steps passed on 8.0.38 and
libmongoc 2.6.1. This brings planned same-history contrasts to 85
distinct paths. Unrestricted comment controls earn no rejection credit.

**Replication and published driver assertions**

The [complete audit](validation/README.md#replication-and-published-driver-assertions)
of `9784f12b3` covers contract `88475b20f3baa138`. The 57 selections
account for 9,686 histories. MongoDB matched 92,630/92,743 steps,
the private C driver matched 629/683 programs and 6,294/6,303
modeled assertion sites matched. Nine sites differ across four
cases. Keep 2,400 gated sites and two ignored sites separate.
The [index](validation/replication-findings.md) regenerates under
two hash seeds. All 392 links resolve to the named rules or
decisions. The lookup rejects changes to counts, paths and control
attribution. All 36 focused reporting, assertion and maintenance
tests passed. Later revisions have separate validation.

**Write command option types**
(`fe444c3eb8c46fb5`, 10,012 histories, 3,963 rules and 2,132 source documents).

The five write command tables contain 68 options. Check 63 typed
fields in isolation and use successful writes with two different
comment types for the rest. Both paths require an intermediate read
before the control and a final state check. All 2,659 offline tests
passed. The 136 live histories passed 670/680 steps with no missing
observations. Two differences account for all ten failed positions.

On both wire and C paths the delete with a binary limit succeeded,
the first read showed one missing document and the valid delete
affected zero. Both final reads passed. For bulkWrite both paths
rejected the malformed namespace metadata. They also rejected the
control with an empty field list (6371602 on the wire), and both final
reads showed the insert was absent. Keep these controls distinct from
the driver programs with actual encrypted fields.

**Delete limits, direct connections and index option types**
(`703f666b15435d10`, 10,092 histories, 3,975 rules and 2,135 sources).

The release parser tests require error 9 for −1, 2 and 0.5.
All numeric tests, controls and readbacks passed on the wire and in
the C driver. The topology restriction explains why the earlier
positive bulk schema control did not establish acceptance. On a
replica set both namespace metadata controls passed. The standalone
rejection also passed. The earlier run at `111529736209b1bd` had
17 unchecked calls after omitting primaryPreferred from the direct
replica event. Apply the Single topology rule to simple commands.
All 17 calls now have verdicts. The earlier 400 read steps passed.

All 2,671 offline tests passed. The live selections matched all
128 boundary steps, 678/684 write option steps and all 294 index
steps. Both binary delete limits still succeeded. The same three
checks failed on each path. Index coverage includes all 29 option
rows and verifies the catalog after each command. The operator suite
passed 9,346/9,352 steps. Three prior date cases differed on both
paths and four independent checks differed. No step was unchecked.

**Collection and database option types**
(`9a75cfd4dd54e8c3`, 10,168 histories, 3,982 rules and 2,135 source documents).

Check all 38 option rows of create, renameCollection, listCollections,
listDatabases, drop and dropDatabase. Verify stored declarations and
effects after each request. Bind the source UUID on same-database
renames. Check competing data before replacement and confirm names
and rows after rejected drops. The 32 type pairs and six comment
controls use independent wire and C namespaces. All 2,676 offline
tests passed. All 77 live histories including setup and all 472 steps
passed. Across the contract 193 distinct option paths have a planned
comparison. Of these 168 have a type pair, 53 have a value pair and
28 have both.

**Preferred boundaries at the release tolerance**
(`6b02d37ac1b3c575`, 10,192 histories, 3,984 rules and 2,135 source documents).

Check the 12 decimal series with four and seven requested buckets,
a descending identifier order, an exact member list and count,
and a common typed value on adjoining boundaries. Require finite
doubles within 0.0001 of the nominal cut. All earlier histories are
unchanged. Of 48 additional aggregate calls, 44 matched. Both R80
cases still differed on wire and C paths. No input lies within
the error allowance of any modeled cut. These controls distinguish
a boundary discrepancy from a full partition match without assigning
credit to a failed exact comparison.

All 2,682 offline tests passed. The complete bucket suite matched
438/462 steps. All 20 earlier exact differences and 32 failed
independent comparisons remain. Every final read passed.

**Option attempts without credit**

Keep every uncredited option witness even if a different contrast
at the same path passes. A pair distinguishes the expected rejection
position, the positive control and the positions without credit.
The structural manifest and contract digest stay unchanged. All 35
focused option tests passed, including a second type rejection at
the same field and isolated failures on either side of a pair.

**Bucket membership, scaling and isolated R80 endpoints**
(`b78ab7cb9edc09ad`, 10,242 histories, 3,990 rules and 2,135 documents).
All 2,687 offline tests passed. The focused MongoDB audit checked all
818 steps across 166 histories. It matched 630 steps and 148 complete
histories. All 48 membership-only aggregates passed, as did 44 of 48
integrally scaled aggregates. The four scaled failures used R80 on
the wire and through libmongoc. For a one-document group at the
integer midpoint of each nominal R80 interval in one decade, all
80 comparisons failed on each path. On each path 41 first differed
at the lower endpoint and 39 at the upper endpoint. These related
positions need not imply distinct defects. The earlier 20 exact
and four tolerance failures remain, with no match among 32 separate
published comparisons. No failed position prevented the next
independent selection or the final source check.

**Role and user option types**
(`136699ecfa390ec3`, 10,344 histories, 3,994 rules and 2,135 documents).
All 2,692 offline tests and all 622 MongoDB steps passed across
102 histories. The 16 commands cover 71 manual option cells on
70 distinct paths. Each of 51 constrained paths has an isolated
binary type rejection on both the raw and monitored C paths.
Each includes an unchanged-state read, a typed control and a final
metadata observation. Verify existing user UUIDs after updates and
empty started-event bodies for account creation and updates on
success and failure. Do not claim an invalid-type witness for any
of the 16 comments, two password inputs or the switch that
requests stored credentials.

**Query shape option types and values**
(`48903878c0f4ef62`, 10,394 histories, 4,000 rules and 2,139 documents).
All 2,697 offline tests passed. The MongoDB check passed 540 steps in
66 histories including replica setup. The 24 paths across five
commands include 19 isolated type pairs, five additional value pairs
and five unrestricted comments. The filter controls check two
competing collations, replacement, removal and clearing plans without
losing filters. The replica cases check the empty inventory after
rejection, bind the installed hash to its debug record, apply the
setting at a new threshold and remove by shape before a final read.
A blocked read in the same C history as a malformed setting has a
separate binding for its reply code.

**Cursor and capped collection option controls**
(`872d1ac8fd1f0e98`, 10,420 histories, 4,007 rules, 2,142 documents).
All 2,703 offline tests and all 372 MongoDB steps passed in 26
histories. The first runner attempted to encode a reference to a
cursor before its opening reply and left 65 C calls unchecked.
The same frozen contract now encodes these five programs one call
at a time on a single client, with a registered cursor schedule
and a checked 64-bit binding. All nine isolated type pairs and
two value pairs passed. Rejected continuations and kills preserved
the unread row, an empty batch and a later insert. Conversion and
copy checks include index survival, separate insertions and the
release size and time-series errors.

**Diagnostic command options**
(`a948f5529d406c44`, 10,470 histories, 4,011 rules, 2,142 documents).
All 2,709 offline tests passed. The focused
[diagnostic suite](interface.md#diagnostic-option-types) checked 356
positions in 50 histories. The ten differences were the same five
substitutions on both paths. MongoDB 8.0.38 accepted generic binary
instead of rejecting it for `dbHash.collections` and the `validate`
options `full`, `repair`, `metadata` and `checkBSONConformance`.
The manuals specify the types. They do not explain those outcomes.
Keep the strict predictions open. All typed controls and follow-up
state checks passed. The separate published note on initial filter
installation disagreed twice. Neither comparison changes the
primary profile verdict.

**Resharding commit readiness and independent completion**
(`0f607f03a4bb2cc1`, 10,471 histories, 4,012 rules, 2,144 documents).
Both selections passed all 2,716 offline tests. In 8.0.38,
`resharding-fields` passed 324 steps in 30 histories and
`preset-resharding` passed 26 in two. The original interval and the
[separate clone-timestamp schedule](interface.md#redistribution-and-key-removal)
both reached forced retry and checked the replacement identity.
Code 339 still fails the commit. The simulated reply tests establish
that only a successful completion on the existing socket permits
postconditions after that error. Neither live selection exercised
this branch. An [option reader](../../../tests/mongodb/contract/option_report.py)
can reconcile individual paths against a frozen audit.

**Map-reduce functions and backup deadlines**
(`3c3036da26a213c6`, 10,514 histories, 4,024 rules, 2,146 documents).
Both selections passed 2,724 offline tests. All 156 steps in the 32
[map-reduce histories](interface.md#map-reduce) passed. The two
independent predictions from the narrower manual type list failed.
Supplying a BSON null finalizer returned the unfinalized sums on
both paths, as predicted from the release declaration.

The [backup suite](mongo80/backup_barriers.py) checked 325 steps in
34 histories. Fourteen failed. MongoDB accepted binary for `lock`,
`fsyncLockAcquisitionTimeoutMillis`, `$ownOps` and `$all`, and a string
for each spelling of the timeout, on both the raw and C paths. Neither
250 ms request produced a failure within the ten-second observation
window on a primary with a prepared write. Both succeeded after each
transaction decision. Preserve the two deadline failures separately
from the twelve type differences. No later observations were skipped.

**Isolated option evidence**
([combined audit](validation/README.md#isolated-option-controls)
of `88f61e67f`, contract `6b02d37ac1b3c575`).
All 57 selections reconciled. The main selection repeated in full
after a failed commit left 13 steps unchecked. Preserve the
[initial audit](validation/option-interrupted.json) alongside the
[repeat](validation/option-controls.json). There were 95,006 passing
MongoDB steps and 141 failed, 629 passing private C programs and
54 failed. All 460 option lookups and 406 comparison links checked.
There is a passing control and rejection for 193 option paths.
A passing pair does not remove other missed attempts.

**Router options and unchanged routing state**
(`0a3651171f42fc52`, 10,526 histories, 4,031 rules, 2,146 documents).
All 2,731 offline tests and 288 steps across 17 scheduled histories
passed. The [router suite](interface.md#router-option-types) checks
26 type contrasts on seven commands and independently checks the
representation of the catalog's range size. Ten of fourteen integer
comparisons matched. All five observations of the default 128 MiB
per path matched. The configured 256 and 512 MiB values matched the
numeric requirement and failed the integer requirement on both the
raw and simple C command.

**Zone and chunk selectors on the router**
(`e47d35a5f7c1f697`, 10,536 histories, 4,041 rules, 2,147 documents).
All 2,736 offline tests and all 260 MongoDB steps in 20 histories
passed for `range-option-types`. All eleven manual paths have type
controls. Each endpoint also has an isolated reversed-range control.
Check membership, assignment, exact intervals, both medians and
all documents on the raw and C paths. The raw commands use the
bound collection UUID. The C batch looks up chunks by namespace
and checks each UUID against the original binding.

All six independent ErrorReply comparisons differed. Each malformed
split was rejected with a message. The initial strict raw checks
found no code for any selector. Preserve the strict error fields on
both paths and independently apply the C driver's defined error
mapping, including its query-failure fallback. The final run had no
skipped steps. The initial driver encoding error was a local harness
issue, excluded from server evidence.

**Chunk and range transfers on two populated members**
(`dbcb256a46b73a3b`, 10,544 histories, 4,047 rules, 2,147 documents).
All 2,740 offline tests and all 636 MongoDB steps in 16 histories
passed for `move-option-types`. Match thirteen isolated manual
type pairs and two unknown-recipient value pairs, plus the release
range deletion field and explicit optional Boolean controls.
Compare full sorted chunks, both sides of the moved interval and
new writes to each owner through the router. Raw checks additionally
require exact document residence on each member after each rejection
and after the blocking transfer. Both aligned and interior ranges
retained the expected endpoints and database primary.

**Explicit collection recipients**
(`39a624144391b163`, 10,548 histories, 4,050 rules, 2,147 documents).
The `recipient-option-types` gate passed 2,743 offline tests and
all 228 MongoDB steps in eight histories. Check both explicit
recipient paths with a binary substitution, a missing shard name
and a registered recipient. Require rejection of omission for
a move. With two populated shards, key removal consolidated all
eleven rows on the requested member. The independent unique label
index admitted one new row and rejected a duplicate of a row
from the original primary. The other collection stayed on its
original owner in the move controls. All four positive commands
satisfied the five-minute minimum by the router clock.

**Registration, placement and merge boundaries**
(`9859d37438dd585c`, 10,558 histories, 4,059 rules, 2,149 documents).
All 2,747 offline tests passed. The registration selection passed
254 MongoDB steps in 18 histories and the range rerun passed
260 in 20. Check five isolated option types and four distinct
value contrasts. The exact private replica address was supplied
only to the frozen registration batch. Two retries of identical
registration left both stored topology timestamps unchanged.
Compare the collection key in order, all cuts during a rejected
merge and the retained membership after removal of a single zone.

The original mixed-type merge request lacked a code on both paths.
Check the full ErrorReply separately for malformed merge bounds
and all three split selectors. All eight strict comparisons differed.
The C error mapping and all later observations passed.

**Local Search validation and opaque definitions**
(`595965e5985c8b69`, 10,568 histories, 4,064 rules, 2,149 documents).
All 2,750 offline tests and all 128 MongoDB steps in ten histories
passed for `search-option-types`. Nine options have local rejection
and positive controls. For sixteen more command and field
combinations check the UUID, complete forwarded request, successful
control and propagation of a deliberate service error. Both update
selectors are exercised. The option audit separates these cases under
`forwardedType` and `forwardedPair`. They earn no credit for local
type rejection or hosted validation. The published test chooses
code 207 solely to test propagation.

**Administrative option controls**
(`137ad9a6a6859f37`, 10,584 histories, 4,067 rules, 2,149 documents).
Both hash seeds agreed. All 2,754 offline tests passed. The focused
MongoDB run matched 224 of 232 steps across 28 histories with no
unchecked steps. The first run had left 14 steps untested when an
unexpected configuration change invalidated their initial state.
A separate voter for each force case now preserves the other
administrative checks. In both transports the binary force option
was accepted and the version advanced by more than one. The next
request using the original version plus one therefore failed. The
two command verdicts and both version reads disagreed in each
transport. The strict type and version requirements stay open.
The ordinary version change, maximum time, commitment, resize,
default concerns, oplog, write barrier, background compaction and
connection checks passed.

**Live operations, stepdown and clean shutdown**
(`332cc4b69c783e31`, 10,592 histories, 4,073 rules, 2,149 documents).
Two manifest seeds agreed, 2,760 offline tests passed and 125
of 131 MongoDB steps matched in 14 histories. All steps ran.
Shutdown required two option rejections and a clean process exit.
Interruption checked the same tagged worker and quorum changes
covered a two-index build under success and a unique-key conflict.
MongoDB accepted a binary force flag during stepdown in each
transport. The primary was already secondary on the next read
and the subsequent typed stepdown failed. The six mismatches
remain visible. After observing the secondary, release the voter
by zero freeze. A bootstrap hello now waits for election readiness
before teardown without earning additional step credit. The
initial teardown timeouts did not recur.

**Completing the typed manual option inventory**
(`204855ce7ea05765`, 10,610 histories, 4,083 rules, 2,150 documents).
Two hash seeds agreed and 2,774 offline tests passed for the
full-run snapshot. The focused sampling and compaction cases
matched 130 of 130 steps, account options 34 of 34, dynamic
selectors 12 of 12 and file rotation 13 of 14. A binary comment
on logRotate succeeds despite the command page's string type.
The generic comment field permits arbitrary BSON. Certificate
rotation checked the original and replacement leaves separately.
The scope has 382 ordinary type pairs, 16 forwarded controls,
two process exit pairs and two dynamic value comparisons.
These are planned counts. Two typed setAuditConfig paths still
need an Enterprise deployment. The remaining 56 unrestricted
paths do not have a documented wrong BSON type. Keep all original
manual interpretations and test results independently queryable.

**Unrestricted BSON comments**
(`a595e3ebfbde7b3f`, 10,629 histories, 4,086 rules, 2,150 documents).
Both hash seeds agreed. All 2,777 offline tests and 132 focused
MongoDB steps across 23 histories passed. Each of 18 additional
comment fields has a second literal type across the frozen plans.
All 56 unrestricted option paths now have two or more planned types.
The audit separates the types that received passing observations,
including clean shutdown, and keeps failed attempts. The new cases
inspect whole settings documents on creation and readback, both
capped destinations, index filters and the backup lock lifecycle.
Literal type coverage alone cannot prove an effect on diagnostics.

**Numeric collation on strings and arrays**
(`751faaae099e3429`, 10,649 histories, 4,092 rules, 2,151 documents).
The pinned sort test and manual define unsigned runs, a 254-digit boundary,
separator behavior and array extrema independent of the matched member.
The model retains original spelling and distinguishes lexical controls.
The 2,782 offline tests passed. MongoDB 8.0.38 matched all 752 steps
of 52 collation histories including 20 new raw and C programs with
354 steps. This focused result leaves the broader reference audit separate.

**Case, accents and locale-specific order**
(`3cadbd222aa7fab1`, 10,677 histories, 4,099 rules, 2,152 documents).
The release factory tests and manual define a finite US English and
German domain. The 28 new histories use 35 profiles in 51 comparisons
through raw queries and C collection operations. They check original spellings,
directed sorting, equality, upper bounds and counts. All 2,788 offline
tests and 2,236 live steps across 80 collation histories passed. Other
alphabets and general ICU behavior remain open.

**Collation declarations and persistence in the catalog**
(`3cb8fc15eece97cb`, 10,867 histories, 4,111 rules, 2,152 documents).
All 2,793 offline tests passed. The raw and C catalog cases cover 66
invalid and 29 valid declarations each. MongoDB matched the specified
rejections, empty catalog after rejection, reuse of the name, stored
types, expanded defaults and index inheritance. The combined collation
selection passed all 2,996 steps in 270 histories. The release input
ledger now identifies rejected values on 349 of 748 paths. This count
does not imply the command failed for the designated reason.

**Counterexamples for release catalog fields**
(`335c3e65c6211568`, 10,897 histories, 4,116 rules, 2,152 documents).
The 15 new pairs change just one field in each creation, build or
listing command. Both raw and C plans check the catalog between
rejection and the valid request. All 2,797 offline tests passed.
MongoDB matched all 162 steps in 31 selected histories, including
replica initialization. The downstream findings reader also verifies
the source position and minimum time of early failpoint replies.

**Atomic changes on typed collMod requests**
(`7ad389f1324c31ad`, 10,943 histories, 4,119 rules, 2,152 documents).
The 23 paired fields cover secondary indexes, validation policies,
image capture, capped counts, views and time-series changes. Compare
independent state before and after rejection and again after the
valid request. The syntax ledger excludes the 21 designated negative
inputs from its positive counts. The other two fields come from the
release declaration. All 2,802 offline tests passed. MongoDB matched
314 of 314 steps in 47 histories, including replica initialization.

**Collection UUID and statement number types**
(`fa3b94787988ce3d`, 10,983 histories, 4,123 rules, 2,152 documents).
The 20 pairs bind the UUID from a verified catalog reply or assign an
int32 statement number or vector. They check the original namespace,
indexes and rows between rejected requests. The registered C adapter
resolves the current UUID after the listing on the same client. All
2,806 offline tests passed. MongoDB matched 754 steps in 40 histories.

**Encrypted field and metadata declaration shapes**
(`6803b7c63e4de44c`, 11,097 histories, 4,127 rules, 2,152 documents).
The 57 raw and 57 C histories check range declarations, command
envelopes on ordinary public fields and empty compaction. Each negative
case has independent state checks. Metadata validation uses synthetic
identifiers and no external key service. All 2,811 offline tests passed.
MongoDB matched all 1,638 steps in 115 histories with replica setup.

**Privilege resource and action documents**
(`982e98c765a7d851`, 11,153 histories, 4,131 rules, 2,152 documents).
For four role commands and seven nested paths the unassigned-role
histories check type errors, required keys, conflicting selectors and
mixed action lists. Every negative input is followed by a role lookup,
then the valid control and cleanup. MongoDB matched 700 steps across
56 raw and C histories. All 2,814 offline tests passed.

**Session selector types**
(`58e1e0db73340d5f`, 11,215 histories, 4,135 rules, 2,152 documents).
MongoDB matched 591/591 steps across 95 histories, including 31
selector controls on both paths. Check the original open cursor
on the wire after a malformed request, distinguish refresh from
end and kill for child selectors, and read the complete result
with libmongoc. The 2,818 offline tests passed.

**Greeting option declarations**
(`8829484ab78e31de`, 11,238 histories, 4,138 rules, 2,152 documents).
MongoDB matched 77/77 steps over 13 raw and 10 monitored histories,
including compression, topology version, timeouts and client flags.
Check a valid follow-up greeting and retain the connection ID on
the wire. The 2,822 offline tests passed.

**Independent session deployments**
(`8829484ab78e31de`, same specification). Schedule only the
already isolated session kill groups in the bounded MongoDB pool.
On this host with the same 2,048-task limit, the reference part of
`declaration-sessions` took 21.376 s after the change and 63.939 s
before. The same 63 distinct history hashes, 33 deployments in order,
95/95 histories, 591/591 steps and passing rule counts matched.
Compilation and offline tests took another 118.151 s in the second
run (2,823 tests). No deployment was merged or dropped.

**Read metadata and cursor terms**
(`0cb7a588e9281eaf`, 11,252 histories, 4,144 rules, 2,152 documents).
The 2,826 offline tests and 76/76 MongoDB steps passed in
16 histories. Reuse the exact observed clock in a causal read,
retain the capped cursor across a malformed getMore and check
typed operation keys, read concern switches and a router hedge.

**Reconciled typed option audit**
([evidence](validation/README.md#typed-option-evidence), revision
`b66d66a984`, 10,610 histories, 4,083 rules, 2,150 documents).
All 99,976 MongoDB steps have a verdict. There are 340 mismatches,
54 failed private C programs and 525 differing independent
predictions. Of 460 manual option paths, 373 have an isolated
passing comparison. The evidence preserves 12 paths with no
matching predicted type rejection and one with mixed results.
All 6,303 executable published assertions have a verdict.

**Transaction type predictions**
(`027a4479ba66325a`, 11,264 histories, 4,146 rules, 2,152 documents).
After registering the focused command-line selection, 2,829
offline tests passed. MongoDB matched 92/104 steps. All eight
malformed starts, all four malformed recovery token rejections
and the intervening empty reads passed. All four well-typed
finish retries returned NoSuchTransaction (251). Eight later
positions remained unchecked. Review implicit abort semantics
against the driver specification and release tests before
claiming an outcome for invalid recovery tokens.

**Write declaration types**
(`1ad58c356725f851`, 11,280 histories, 4,149 rules, 2,152 documents).
All 2,832 offline tests and 80/80 MongoDB steps passed. Confirm
both initial records after rejecting one malformed bulk field,
a deletion flag or a findAndModify batch field. Check the chosen
record, upsert identifier or removed record after the typed write
on the wire and through the C database command.

**Transaction errors and visible state**
(`e4a83fd43571184b`, 11,284 histories, 4,152 rules, 2,154 documents).
The initial token prediction assumed that every malformed finish
left the transaction active. The driver specification at lines
813–816 allows an implicit abort. Two pinned release tests require
code 251 after abort. Check both possible states against a shared
decision, including explicit negative tests for inconsistent replies.
All 2,833 offline tests and 164/164 MongoDB steps passed. All eight
finish retries reported 251. The four inside reads reported 251
and all eight outside reads were empty. All eight new transactions
on the same parent committed with the higher number. The surviving
branch passed offline checks only. The first run remains at
`857c5b5f6b`.

**Administrative selector types**
(`81f154d367eac22b`, 11,302 histories, 4,158 rules, 2,154 documents).
MongoDB matched 112/112 steps across 21 histories. The raw and
C commands cover parameter filtering, unchanged 8.0 version,
strict metadata errors, limits and settings inventory. The
initial offline run flagged six new optional reply positions.
After verifying and registering exactly those positions, 2,838
offline tests passed. All six dataSize replies included estimate.

**Storage field types**
(`4d2a2da4ecd9f8c1`, 11,307 histories, 4,161 rules, 2,154 documents).
MongoDB matched 44/44 steps in six histories after the same six
reply positions were registered in the offline tests. All 2,842
offline tests passed. Require the correct temporary flag and UUID
across renames, the record ID setting and row after a rejected
modification and both keys after bounded replay.

**Typed query sources and targets**
(`0b1572f17fe41b1b`, 11,319 histories, 4,166 rules, 2,154 documents).
The four additional raw analysis commands and two monitored
calls required updating stale counters and the first positive
preference example. With those checks exact, 2,846 offline tests
and 83/83 MongoDB steps passed. Read the declared feed through
getMore after rejection and check change stream visibility
on the selected shard against data on both owners.

**Raw placement declarations**
(`dff9cf7fd4947d6f`, 11,323 histories, 4,169 rules, 2,154 documents).
MongoDB matched 71/71 steps over five histories. An alias argument
was skipped by the table walk. Use the literal first entry of a
registered alias, mark malformed input explicitly and retain only
the typed namespace as a positive. The UUID, ordered key, indexes,
records and single-shard hashed layout checks passed. The offline
suite passed 2,849 tests.

**Resharding declaration types**
(`250e4a573a622e83`, 11,323 histories, 4,172 rules, 2,154 documents).
All 378 ordinary and 50 preset steps matched MongoDB across 30
and two histories respectively. The 13 added type checks cover
six distribution fields, three zone fields and four preset fields.
Keep the preset controls on the isolated test-command profile.
The offline suite passed 2,851 tests.

**Optional Boolean parser examples**
(`c341746912aceab8`, 11,365 histories, 4,175 rules, 2,154 documents).
The pinned IDL test distinguishes omission and both Boolean values
from null, BSON undefined and the string abc. Keep other unproven
types custom. Check 21 read flags through raw BSON and C commands.
All 258 steps passed in 42 histories. The offline suite passed
2,853 tests.

**Optional Boolean writes and catalog**
(`69463e31bcb6cc08`, 11,385 histories, 4,178 rules, 2,154 documents).
Check ten further fields with the same three malformed examples.
Require prior contents after rejected writes, preserved timestamps
or the selected deletion on success, and typed catalog and settings
controls. MongoDB matched 186/186 steps in 23 histories including
setup. Repeating the read suite with the shared nested replacement
helper passed 258/258 steps. All 2,856 offline tests passed.

**Optional Boolean routing fields**
(`c29057aeec43c541`, 11,393 histories, 4,181 rules, 2,154 documents).
The new raw and C sharding and migration histories passed 510/510
steps over 15 histories with setup. They isolate eight fields on
four commands, including both spellings of the moveChunk options.
The existing migration suite passed 636/636 steps in 16 histories
using the shared boundary and write checks. All 2,857 offline tests
passed.

**Certificate command field types**
(`0f878e43670a1132`, 11,394 histories, 4,182 rules, 2,154 documents).
Verify the two alternate syntax string fields with a registered
test certificate on a private socket. Anonymous identity persisted
after both malformed commands. The named control, effective role,
read and logout passed. All 120 MongoDB steps across 16 histories
and 2,858 offline tests passed. Check the exact membership and
registration order of the certificate group.

**Private exchange and forwarded fields**
(`f8f5dc3233ddb753`, 11,395 histories, 4,185 rules, 2,154 documents).
MongoDB matched 83/83 exchange steps over 21 histories and 65/65
forwarded steps in nine histories. The raw controls exercise all
eight exchange shapes, five constant documents and three settings
fields on three reads. Three new conditional checks belong to
the two-cursor response. All 2,860 offline tests passed.

**Sample metadata declaration types**
(`f1aa42e8c9501926`, 11,395 histories, 4,188 rules, 2,154 documents).
The sample marker suite passed all 340 steps over 36 histories
including setup. Isolate eight sample UUID paths, the two original
documents across four write forms and three optional shard key
flags. Keep bulk write effects separate from the sampled query
witnesses. The offline suite passed 2,862 tests.

**Shared offline checks for complete MongoDB suites**
(`f1aa42e8c9501926`, 11,395 histories, 4,188 rules, 2,154 documents).
With `--also-suite`, verify the same digests at every fresh worker
and record separate deployments and verdicts. All 2,865 offline
tests passed. Exchange, forwarded options and certificate login
matched 268/268 MongoDB steps in 46 histories, with three audited
reports. The combined invocation took 139.655 s including 123.051 s
of preparation and offline tests. Recent separate runs spent a
combined 403.539 s in those phases on their respective snapshots.
This comparison sums the repeated work across invocations.

**Bucket flags and supplied upsert framing**
(`e17ff72fb8cc8e8d`, 11,395 histories, 4,191 rules, 2,154 documents).
Time series routing and catalog checks matched all 76 steps over
11 histories, including the logical index retained after a rejected
bucket drop. Supplied upsert checks passed 120/120 steps in 32
histories with inline and sequence input. The shared offline
check passed all 2,867 tests.

**Split pipeline and batch metrics flags**
(`a2002718b7de7f10`, 11,395 histories, 4,193 rules, 2,154 documents).
All 115 split aggregation steps, 43 cursor metrics steps and
258 repeated read checks passed, with 76 histories across the
three reports. Each malformed getMore left the original cursor
able to deliver the four remaining records and its batch metrics.
The shared offline gate passed 2,868 tests.

**Document omission and scan tokens**
(`773415733722b26d`, 11,409 histories, 4,198 rules, 2,154 documents).
The 2,871 offline tests passed. MongoDB matched 229/229 scan steps
and 400/400 read option steps. The document comparison matched
82/96 with a verdict on every step. Explicit null differed in
all seven raw cases (TypeMismatch) and seven C calls (command
failure). The generic object prediction on the deprecated field
matched. Preserve the release description and manual input shapes,
including both checks on this disputed case. Omission, empty
documents and all following controls matched.

**Shared arguments and version envelopes**
(`987c7dfa2f277035`, 11,409 histories, 4,201 rules, 2,154 documents).
All 2,872 offline tests and 191/191 placement and participant steps
passed. The metadata and shared argument suites matched 231/236
steps. MongoDB returned cursors for binary values at five typed
fields. The original controls still ran. Four earlier independent
published checks differed again. Of 748 release input paths, 703
have a planned outside-domain rejection. The other 45 include
42 custom parsers, two ignored fields and one competing declaration.

**Independent document and metadata predictions**
(`8ed36d743b745569`, 11,409 histories, 4,204 rules, 2,154 documents).
All 2,874 offline tests passed. On MongoDB 8.0.38 the three affected
suites matched 313 of 332 primary assertions and 19 of 25 independent
predictions. All 14 null find arguments returned TypeMismatch on both
paths. Five reads with disputed metadata returned the expected ordered
rows. Preserve all 19 primary discrepancies and the six independent
misses in the affected selections. No steps went unchecked.

**BSON forms for eighteen named parsers**
(`de8f0e5a9f38c0b7`, 11,409 histories, 4,204 rules, 2,154 documents).
Coverage now identifies 727 of 748 input paths with planned rejections.
All 2,876 offline tests passed. Five MongoDB 8.0.38 suites matched
1,906 of 1,912 primary steps. The six differences are the accepted
delete limit and the resulting readback and count on the wire and C
paths. Both independent map checks still differ. All steps received
verdicts.

**Commit times, index hints and shard identifiers**
(`04e2adb706730b29`, 11,419 histories, 4,208 rules, 2,154 documents).
Require typed controls and postconditions on twelve more paths,
including the cursor position and membership before a move.
All 2,880 offline tests and 1,612 MongoDB 8.0.38 primary steps in
five affected suites passed. The six independent migration assertions
still differ. No step was skipped.

**Unrestricted BSON fields and complete type inventory**
(`f75b2795cb8548a5`, 11,467 histories, 4,213 rules, 2,154 documents).
Of 748 input paths, 739 have planned type rejections. Six have a
positive prediction for every BSON type, two are ignored and one
has competing declarations. All 2,886 offline tests passed. All
657 steps in the six-field type suite matched MongoDB 8.0.38.
The four focused suites combined matched 962 of 963 steps. The
oplog marker conflict remained and its independent read prediction
matched. All scheduled steps received verdicts.

**Release input evidence and single-field controls**
(`f75b2795cb8548a5`, 11,467 histories, 4,213 rules, 2,154 documents).
Publish rejection occurrences, successful control positions and per-tag
examples with separate pass counts in the next reference audit. The
structural check finds 627 of the 739 rejection paths have a same-history
control before any reference verdict. All 2,889 offline tests passed.
Five focused MongoDB selections matched 1,661 of 1,671 primary steps and
four of ten independent checks. Four known read discrepancies and six
delete-limit effects remained. No steps were skipped.

**Nested forwarded fields on the private member**
(`0367533f47b35200`, 11,467 histories, 4,213 rules, 2,154 documents).
Check the same request with a malformed and typed value on each of
25 runtime constant paths and two original insert fields. Query the
router before each typed write. All 2,889 offline tests passed and both
MongoDB suites matched all 439 steps.

**Shared request contrasts**
(`405e7a2c54775a3b`, 11,473 histories, 4,213 rules, 2,154 documents).
Compare one field at a time on 17 generic paths across the Stable API,
read preference, read concern and private metadata controls. All 2,892
offline tests passed. The three MongoDB selections matched 365 of 370
primary steps and five of fifteen independent checks. The five known
metadata discrepancies remained. No step lacked a verdict.

**Catalog definitions, storage and sampling controls**
(`6f6751e223dfbda3`, 11,473 histories, 4,213 rules, 2,154 documents).
Retain named collation options while correcting them. Check the same
namespace after rejected primary index, flags or storage defaults.
Vary one field in catalog listings, statistics and shard key sampling.
All 2,895 offline tests passed. All 1,114 MongoDB steps matched in
catalog-declarations, collation-catalog, storage-statistics, engine-options
and shard-analysis-command.

**Query dispatch, scan tokens and external formats**
(`745b309956cde8c1`, 11,477 histories, 4,213 rules, 2,154 documents).
Check typed host metadata and statement ids. Retain the complete
natural scan around bad and valid resume positions. Isolate the nested
shard selector. Require a command error on an unknown storage or file
format before supplying the private stream to a valid aggregate.
All 2,896 offline tests and 556 MongoDB steps passed across
split-aggregates, scan-resume, declaration-hello, declaration-queries
and external-pipes.

**Feature compatibility, bucket limits and empty compaction**
(`ac12a2a5fdb6453c`, 11,477 histories, 4,213 rules, 2,154 documents).
Reject one malformed field on an otherwise complete confirmed start
request targeting 8.0. Vary each bucket limit separately. Correct only
the padding factor on an empty state and verify the owner again.
All 2,899 offline tests and 689 primary MongoDB steps passed across
version-phases, shard-fields and encrypted-catalog. All three competing
shard-only predictions differed on the ordinary replica set.

**Release field audit**
(`de8f0e5a9f38c0b7`, 11,409 histories, 4,204 rules, 2,154 documents).
[Audit and reproduction](validation/README.md#release-field-declarations)
for `6611347cfb`. All 108,775 MongoDB steps received verdicts and
108,417 passed. Private C programs matched 629 of 683. The 19 new
failed positions passed the independent check on the same response.
Retain the earlier timing result even though the delay passed here.

**Recipient task counts and timing**
(`69708ea77a2c9f55`, 11,477 histories, 4,213 rules, 2,154 documents).
Reject zero, 257 and a string before starting either five-minute
clock. Check documents and original placement before applying the
lower or upper limit. Both focused runs passed 2,899 offline tests
and 161 MongoDB steps. The first run (`9ffe8ebb8dfdd98e`) had a
different field order. Only the second run preserves order for
a single-field contrast.

**Coordinated and synchronous input controls**
(`69708ea77a2c9f55`, 11,477 histories, 4,213 rules, 2,154 documents).
Retain a separate count for matching requests with a feed writer or
a second connection. Verify both endpoints of the comparison, the
exact registered schedule and every step of the surrounding history.
Preserve the literal first key on the lowercase sharding alias.
All 2,901 offline tests and 607 MongoDB steps matched in
declaration-queries, declaration-placement, resharding-fields
and preset-resharding.

**Transaction field types after a known decision**
(`099c17f91cb6323a`, 11,482 histories, 4,216 rules, 2,154 documents).
After a successful finish or prepared commit require TypeMismatch
on a malformed replay. Send the ordinary decision again. Commit
must succeed and a second abort report NoSuchTransaction. Check
the stored rows after every attempt. Keep the earlier conditional
outcomes for still active transactions separate.
All 2,903 offline tests and 444 MongoDB steps passed across
prepared and declaration-transactions.

**Later greetings on an initialized connection**
(`e88a3459f5ecd5ee`, 11,483 histories, 4,218 rules, 2,154 documents).
Test the type prediction on a malformed repeated client field.
Check a speculative argument carrying the credential-free marker in
the public C monitoring test. All 2,904 offline tests passed.
Of 159 primary steps across hello-fields and declaration-hello, 152
passed. Code 186 differed from the type prediction of 14. This run
left six later checks without a verdict. The next greeting run
retains the type rule alongside the metadata mutation prediction.

**Restricted arguments and parent selectors**
(`5a622e80968b9ceb`, 11,483 histories, 4,219 rules, 2,154 documents).
Keep the write, selector owner or collection name fixed through
malformed values, correctly typed rejections and omission. Check
both temporary flags. For a child with a transaction number,
remove the entire child identity before selecting the parent.
Verify the example's actual BSON type in the offline gate.
All 2,905 offline tests and 837 primary MongoDB steps passed across
catalog-declarations, oplog-replay and declaration-sessions. All
three independent ordinary replay predictions differed.

**All release rejection paths have a planned control**
(`62ddb5dc9167189d`, 11,483 histories, 4,220 rules, 2,154 documents).
Require separate evidence for 707 supplied synchronous controls,
20 feed or overlapping controls and 12 restriction histories. In
each restriction case require both malformed and typed errors,
then a successful operation omitting only the restricted fields.
The counts describe the specification. A reference run must
establish which controls actually passed.
All 2,908 offline tests passed. Across hello-fields, declaration-hello,
declaration-storage and declaration-sessions, 813 of 814 primary steps
passed. On a repeated client string, code 186 matched the independent
single-use prediction. Code 14 remains the type-first prediction.
The six later steps are now checked and passed.

**R80 additions column**
(`7e631e3130b5a565`, 11,483 histories, 4,226 rules, 2,154 documents).
The manual gives a decade endpoint of 10.3. Score the separate
Renard additions column beginning at 1.03 on the same 80 midpoint,
two scaled and two precision requests per path. All 2,910 offline
tests passed. The bucket suite matched 630 of 818 primary steps,
the same 188 differences. Of 200 independent predictions 160 matched.
The new interpretation accounted for 76 of 80 midpoint replies on
each path and both partitions at each scale. The four remaining
midpoints per path straddle the 5,800 boundary. The raw endpoint
at step 61 was 5,750. Retain the published values and the difference.

**Integer coefficients for preferred numbers**
(`aee840a06f3eb9aa`, 11,483 histories, 4,228 rules, 2,154 documents).
For the eleven other decimal series, independently scale the
minimum whole-number coefficients by powers of ten. Check the
same members, ordering and exact binary64 edges. All 22 command
and 22 C checks matched. Keep the original exact and tolerance
requirements and the R80 readings. The focused MongoDB 8.0.38
run checked 630/818 primary steps successfully and 204/244
separate predicates, with no missing results. All 2,912 offline
tests passed.

**Cursor collection identity and an unchanged continuation**
(`a71d3703f3e532c5`, 11,487 histories, 4,232 rules, 2,155 documents).
All 1,252 previously unmodeled getMore collection occurrences
now have a name or bound-namespace check. A separate state rule
requires error 13 on a wrong ordinary collection. Test an empty
name on its own. The same id on the original collection must return
the eight unseen rows and close. Defer C encoding until find binds
the id. All 16 new and 372 existing capped-option steps matched on
MongoDB 8.0.38 and all 2,916 offline tests passed. The source audit
retains 842 values requiring other parser or validator checks.

**Role array members on public user and role commands**
(`84a02b96b31c8fbb`, 11,503 histories, 4,235 rules, 2,155 documents).
Check role names, qualified documents and the position of a bad
member. Read the original metadata between failed attempts and
compare the successful transition with the local string form.
The input audit classifies another 201 values and leaves 641
for other parsers. All 2,919 offline tests and all 16 cursor steps
passed. MongoDB 8.0.38 matched 286/290 role steps. Both paths saw
success instead of rejection when revokeRolesFromRole received
an empty role or an empty database. All four readbacks matched.
Keep the grammar prediction separate from the published no-op
case involving a missing role.

**View sources, measurement names and nested engine options**
(`29790d5492362ba1`, 11,517 histories, 4,239 rules, 2,156 documents).
The audit now describes named constraints and follows custom
parsers under array and variant branches. It reports 420 remaining
unmodeled occurrences. Check the stored source and a filtered view,
absence of both time-series namespaces, error 72 for dotted or
equal time and metadata names, and the WiredTiger options envelope.
Require a one-field correction and exact catalog readback on both
paths. All 108 focused MongoDB 8.0.38 steps and all 2,923 offline
tests passed.

**Qualified role edits and a missing inheritance edge**
(`92841e723ca209d3`, 11,523 histories, 4,246 rules, 2,156 documents).
After each qualified edit inspect direct and transitive roles
and privileges. All 128 steps matched, including cycles, empty
edits, unheld privileges and a restored edge. The role-member suite
remains at 286/290 primary steps. All four independent predictions
that a complete pair with one empty string may name an absent role
matched. Keep these separate from the nonempty-name interpretation.
All 2,925 offline tests passed.

**BSON names and index eligibility in the empty schema catalog**
(`dc53570a7544fd02`, 11,723 histories, 4,250 rules, 2,158 documents).
Add 200 histories for the 21 literal names, four invalid spellings,
two query modes, both encodings of queries and both interfaces.
All 2,927 offline tests passed. MongoDB 8.0.38 matched 1,012/1,052
steps including setup. Equality creation returned error 6338405
on the wire for minKey, maxKey, null, undefined and
javascriptWithScope. Both paths and both query spellings produced
20 failed creates and 20 corresponding empty catalog replies.
Every range case matched. Keep the table prediction. No field
values were processed. The parser audit retains 250 occurrences.

**Combined audit of the release input controls**
At `ce7b6bdcb9`, all 109,766 MongoDB steps in 27 selections
received verdicts. Of these, 109,406 passed. All 358 earlier
failures recurred. Two additional differences concerned repeated
client metadata and the timing of a replica sync source read.
The 30 private C selections passed 629/683 programs. See the
[input report](validation/input-coverage.md#release-input-declarations)
for 748 paths and the [findings](validation/input-findings.md) for
53 topics. Keep later controls at their separate digests.

**Declared bounds and omitted type in the encryption schema**
(`1177c715922d273a`, 11,739 histories, 4,262 rules, 2,158 documents).
MongoDB 8.0.38 matched 64/68 steps. Both interfaces accepted
the omitted type on an unindexed field and returned its catalog
entry. These four replies passed the independent release checks.
Eight independent checks requiring both bounds failed. The primary
cases for omitted bounds, duplicate keys, the identifier and
unindexed names matched. Keep the two source readings separate.
The runner now checks independent predicates on a decoded final
reply even when the primary check fails. Missing and malformed
replies earn no credit. All 2,931 offline tests passed.

**Candidate key patterns and empty shard identifiers**
(`db195249f8d3336e`, 11,741 histories, 4,266 rules, 2,160 documents).
Exercise 30 malformed candidate keys and three numeric encodings
of ascending order on each interface. With an empty shard name
verify ownership, placement or membership before the valid request.
All 2,934 offline tests and 1,773 primary steps passed across four
MongoDB 8.0.38 selections. All six independent split envelope and
six range atomicity predictions still disagreed. The input audit
leaves 73 occurrences requiring a model.

**Session identity and command staleness**
(`e3867e6deb963199`, 11,749 histories, 4,268 rules, 2,160 documents).
Require a complete parent identity inside lsid and check field
types separately. Verify the original cursor or client read after
each missing id and repeat with the full pair. Check router seconds
in two modes and two integer widths. All 657 session steps and
160/161 metadata steps passed on MongoDB 8.0.38. The single earlier
conflict on $oplogQueryData passed the independent member read.
All 2,936 offline tests passed. The input audit now leaves 24
unmodeled occurrences.

**Boolean arguments across the BSON type table**
(`a7b46db40a26d866`, 11,767 histories, 4,271 rules, 2,160 documents).
Require Boolean values for the eight public find flags using
optionalBool and for aggregate allowDiskUse. Include 20 other
tags per field and numeric zero and one at four widths. All
562 steps in the new selection and 444 published-example steps
passed on MongoDB 8.0.38. All 2,938 offline tests passed. The
release type audit classifies every examined value in this corpus
and separately counts 53,357 ignored occurrences. The custom
parsers still leave other possible inputs open.

**Value eligibility and the empty catalog**
(`5d7a344cfdf3b245`, 11,809 histories, 4,280 rules, 2,161 documents).
Keep the original table and compare the independent implication
of the published value restrictions. MongoDB 8.0.38 matched 1,122
of 1,178 type steps and all 56 independent checks on their replies.
The five additional equality exclusions recur in both spellings.
Unindexed declarations reject four of these names and accept
JavaScript with scope. Each of the 28 create differences has a
separate catalog result. No encrypted values were processed.
The omitted-field selection repeats 64/68 primary and 4/12
independent matches. All 2,940 offline tests passed.

**Two dated R80 additions columns**
(`01a26a4979f47d83`, 11,821 histories, 4,284 rules, 2,161 documents).
Check the mathematical reference at two fixed revisions. Both
R40 columns and 39 of 40 additions coincide. The 31st addition
changed from 5.75 to 5.80. MongoDB 8.0.38 passed all 510 steps
under the August 2024 interpretation. All 32 positions where the
December 2026 column changes an endpoint failed its independent
comparison. The complete verifier matched both columns from each
revision. Retain all earlier full-series and additions results.
All 2,943 offline tests passed.

**Every ordinary decimal interval at two scales**
(`18389086e827f6ae`, 11,901 histories, 4,288 rules, 2,161 documents).
Exercise 912 nominal intervals on each path with two interior
keys per group. Require exact row order, shared boundaries and
counts. All 2,945 offline tests passed. MongoDB 8.0.38 matched
236/240 steps and 76/80 independent exact product checks. Four
partitions covering the first 32 R40 intervals had the wrong
number of buckets, at both scales on the raw and C interfaces.
All source readbacks passed. Keep the whole windows intact.

**URI handles for all 32 blocked call sequences**
(`c506569fc731ac76`, 11,935 histories, 4,292 rules, 2,161 documents).
The 34 separate programs preserve the original accessor order, use legal
inputs from the published URI examples and isolate two read preference
dependencies. All 157 calls matched libmongoc 2.6.1. The 91 calls that
require handles absent in the original tests retain their blocked status.
All 2,948 offline tests passed.

**R40 differences localized to a single nominal boundary**
(`2e4236fd102fc494`, 11,947 histories, 4,296 rules, 2,161 documents).
Each R40 position has its own operation for an exact key, either
neighbour and three interior points. MongoDB 8.0.38 matched 456 of the
480 R40 steps and all 510 earlier revision steps. All 24 differences
use 3.15 or 3.55 across the 3.35 boundary, on both paths. Independent
geometric rounding matched none of the 448 differing R40 predictions.
The two R80 readings still disagree at all 32 changing predictions.
All 2,950 offline tests passed.

**Explicit lower bounds of the wrong BSON type**
(`cf81e4a67b312d5a`, 11,953 histories, 4,297 rules, 2,161 documents).
Bounded date, int, long, double and Decimal128 cases reject a
wrong-type query locally before retrying at the same position with the
correct type. The field-map variant also checks a refused value and a
sorted read. Seven conditional cases gain separate evidence, bringing
the total to 286 local counterparts and 16 server controls. No original
automatic assertion gains credit. MongoDB 8.0.38 and libmongoc passed
all 5,970 queryable steps and all 2,952 offline tests passed.

**Two interpretations of clearing an already-null array slot**
(`27a965c22c6af236`, 11,963 histories, 4,300 rules, 2,162 documents).
Five mixed batches on both paths complement the ten single-document
comparisons. All 20 primary changed-document predictions differed from
the reported modified count. All 20 independent address counts matched
on the same results, including the original non-count fields. Every
readback matched, across 431 of 451 passing steps. Neither the manual
nor the release examples directly states this boundary. All 2,954
offline tests passed.

**Load balanced cursor lifetimes through public C callbacks**
(`22e5ccccf887323f`, 11,969 histories, 4,303 rules, 2,162 documents).
Six separate C programs test a cursor's connection, logical server,
service, operation id and handle. They cover one to three batches,
buffered reads and early destruction with and without unread rows.
All 332 steps passed, including the four published logging programs
and private router initialization. All 2,957 offline tests passed.
No connection pool count is inferred from C command callbacks.

**Argument and encrypted field audit at `7e5c03f0e6`**
The [57-selection report](validation/README.md#command-arguments-and-encrypted-fields) accounts for all 112,299 MongoDB steps, all 683 private C programs and 947 independent comparisons. There were 424 primary step failures. All 64 new differences match a separate source interpretation. All 4,280 rules have at least one scheduled witness.

**Socket loss, server refusal and cursor cleanup**
(`82953c5f41ef05db`, 11,972 histories, 4,308 rules, 2,162 documents).
Three C programs use the published faults on an isolated service.
A lost getMore cannot issue a kill on a new connection. A rejected
getMore with code 7 keeps the original connection through the kill.
Both socket drops require new server connection IDs for the final read.
All three activation counters increased by one. The combined selection
passed all 451 steps and 2,960 offline tests. The external number table
check now verifies 240 entries in three revisions, including the
Preferred_number page as it appeared in May 2016.

**Date displacements before the epoch**
(`f51b6b5c0907a0a8`, 12,046 histories, 4,312 rules, 2,162 documents).
All 2,964 offline tests passed. Of 222 MongoDB steps in
`epoch-parts`, 158 passed the primary requirements. The 64
different direct shifts matched the signed remainder calculation
on both the wire and C paths. Each comparison also checked both
explicit recompositions, the aligned shift and all 42 rows.
The separate component and millisecond controls passed. Calendar
and signed components differ by 1,000 ms for the negative instants
with a fractional second. The signed reading is diagnostic only.
All follow-up reads passed. The earlier `date-math` selection
gave 111/122 with seven epoch and four ObjectId differences.

**ObjectId seconds in server expressions and libbson**
(`e1ac68dad5ecdb89`, 12,059 histories, 4,314 rules, 2,164 documents).
All 2,968 offline tests passed. The private libbson check passed
7/7 programs and 57/57 individual calls with unsigned seconds.
On MongoDB 8.0.38, `objectid-seconds` gave 24/36, `calendar`
79/84, `date-forms` 82/84 and `date-math` 111/122. All 23
ObjectId differences matched the signed interpretation derived from
the release tests. Explicit date and timestamp fields retained their
values. The remaining seven differences were pre-epoch shifts.
All positions received verdicts. The unsigned driver requirement
and signed server reading remain distinct.

**Arithmetic projections on keyed lookups**
(`bc177f6a492ea9d7`, 12,068 histories, 4,322 rules, 2,166 documents).
All 2,973 offline tests passed. The new projection controls gave
267/405 steps. All 75 forced classic plans passed. With
`trySbeEngine`, none of the 75 explanations established a slot
plan for the keyed projection. No result here certifies slot-based
arithmetic. The forced, permissive and default C selections each
had five differences on signed rounding overflow, four on decimal
infinity and twelve error code differences for a remainder with
decimal promotion. All settings and final reads passed. Every
position has a verdict.

**Calendar field width and repeated time zones**
(`0934004e1da8f015`, 12,098 histories, 4,330 rules, 2,166 documents).
All 2,976 offline tests passed. MongoDB gave 68/90 in
`calendar-input`. Of 24 independent comparisons, 20 matched.
All six year comparisons matched unpadded input with a complete
month and day. UTC and the six signed zero spellings preserved
the instant. GMT used the primary fallback. With Z as the option
both predictions failed, including a command error on the wire.
All nonzero offset controls and final reads passed. In the earlier
suites `date-input` gave 57/63 with six Sunday field differences
and `date-forms` gave 82/84 with both signed ObjectId checks
matching. Every step received a verdict.

**Arithmetic on indexed keys, scans and singleton groups**
(`2c6d8fd2af3561ea`, 12,110 histories, 4,333 rules, 2,169 documents).
All 2,977 offline tests passed. The extended `arithmetic-plans`
suite gave 855/1,053 steps. All 75 keyed slot plan checks still
failed and all 75 independent IDHACK checks matched. Both scans
and singleton groups established the requested classic and
slot-based plans on all 300 explanations. All five negative
int32 rounding differences and all four decimal infinity
differences recurred in each of the seven selections. The twelve
decimal zero-divisor code differences recurred on the three keyed
selections and on the forced classic scan and group. Both
slot-based shapes passed every remainder check. All collection
readbacks passed. Every step has a verdict.

**Stable API fields in independent C event checks**
(`ce26233cc62990a7`, 12,110 histories, 4,333 rules, 2,169 documents).
The first offline pass caught an older bucket test expecting
asymmetric API checks. It now requires identical events. All
2,981 tests passed. Of 661 ordinary C comparisons, 589 specify
events and require all three API fields absent on each observed
command. The other 72 cover only parts of the result. The manifest
changed in 61 histories. All appear with the exact revised hashes
in the nine focused suites. Of the 223 independent comparisons
on those histories, 141 matched. Across the nine suites MongoDB
gave 11,850/12,072 steps with every position checked.

**Time zone arguments separate from UTC designators**
(`70bb2ad33e2e1f92`, 12,152 histories, 4,339 rules, 2,169 documents).
After the bucket assertion update, all 2,985 offline tests passed.
The zone selection gave 1,132/1,134 steps. On both paths all 21
operators rejected a Z option with code 40485. Only the two
`$dateFromString` positions differed from the primary prediction.
Both matched the narrower reading. The other 40 comparisons rejected
the alias interpretation. All nine ordinary options, fifteen bad
arguments and independent reads passed. Rechecks gave 68/90 on
`calendar-input`, 82/84 on `date-forms`, 111/122 on `date-math`,
79/84 on `calendar` and 57/63 on `date-input`. No step lacked a verdict.

**Returned integer width and rounding at the leading digit**
(`50a1a5abbe980085`, 12,172 histories, 4,347 rules, 2,169 documents).
All 2,988 offline tests passed. MongoDB gave 58/60 primary steps.
On each path the upper boundary matched widening. The lower
boundary retained int32 and matched the manual's separate type
check. The calculation on a long copy and truncation controls
passed. All 480 leading-digit inputs on each path matched nearest
rounding. None of the sixteen corresponding aggregate results
matched the unconditional zero rule. All reads passed and every
step has a verdict.

**Evidence on the same failed response**
(`50a1a5abbe980085`, 12,172 histories, 4,347 rules, 2,169 documents).
The comparison index now partitions failed steps by a second match,
two failed predicates or no second check. Mark later failures within
each selection and history separately. The 14 index tests passed.
Reprocessing both audits of `82953c5f41ef05db` attributed every
failure. The original set has 282 second matches, 50 double
differences and 133 unpaired steps. Using the latest pool repeat
reduces the unpaired count by one. The new full run is separate.

**Boundary and recovery audit**
The [combined report](validation/README.md#boundary-and-driver-controls) for
`58faffa59b` gives 114,204 MongoDB verdicts. The latest pool repeat
passed one more step than the initial run. The [repeat record](validation/boundaries-repeats.json)
retains both selections and the two focused recovery passes. The
[index](validation/boundaries-findings.md) separates the 464 failed
steps by type of comparison and includes 54 private C program failures.

**Date format tables and validator controls**
(`395d85f7a049b113`, 12,190 histories, 4,353 rules, 2,169 documents).
The two manifest exports agreed and 2,995 tests passed. The format
suite passed 256/272 steps. All sixteen differences involve input
`%U` or `%w`. The separate unknown-directive prediction matched
all sixteen replies, including each C server error. Both output
directives passed. The three related suites passed 82/84, 57/63 and
1,132/1,134. All failed positions have verdicts. The queryable suite
passed 6,072/6,072 steps in 378 histories, including six additional
validator and partial index controls. The automatic analysis errors
remain gated.

**Plain commands on range and unindexed fields**
(`e3144d5a2adaf192`, 12,193 histories, 4,356 rules, 2,169 documents).
Both manifest exports agreed. The offline checks passed 2,999 tests.
The queryable suite passed 6,178 steps in 384 histories. Literal
int32 inserts failed validation on each unbounded fractional range
field. The plain range lookups still returned no rows after a valid
explicit write, and the configured reads returned zero with the
declared BSON type. The unindexed value was present in binary storage
and in the decrypted read by identifier. Its plain string comparison
matched nothing. All five automatic analysis cases remain gated.

**Classic CRUD without provider access**
(`7f8948958dfc36b4`, 12,202 histories, 4,362 rules, 2,170 documents).
Both manifest exports agreed and 3,003 tests passed. The queryable
selection passed 6,258 steps in 402 histories. The plain C client
rejected the operator-free update locally. Eight other operations
reached MongoDB. In particular the rename preserved the entire
stored binary value, and the literal upsert failed validation with
code 121. The fixed killOp identifier is never used in a live call.
No automatic rejection or provider behavior gains a pass from these
controls.

**Local schemas and storage restrictions**
(`793063af8f596c9a`, 12,211 histories, 4,365 rules, 2,170 documents).
The two exports agreed and 3,006 tests passed. The queryable suite
passed 6,339/6,339 steps across 420 histories. Thirteen conditional
cases gained storage controls. Five share the same ordinary string
insert. The input labeled null was stored as Boolean true. The
four validator failures returned code 121 in the reply and C error.
All original client errors and provider requirements remain gated.

**C driver provider construction**
(`c48e1d13291cd673`, 12,217 histories, 4,367 rules, 2,170 documents).
Both exports agreed and 3,009 tests passed. MongoDB selections passed
6,420/6,420 steps in 432 queryable histories and 714/714 in 84 key
vault histories. Three provider configurations passed local client
construction and all three missing prerequisites failed locally.
Neither monitoring nor the refusing connection callback saw traffic.
These checks cover construction only. Key operations and provider
access remain gated.

**Strict API read fields**
(`2acbdcb1e41d7dd6`, 12,293 histories, 4,372 rules, 2,170 documents).
The two exports agreed and 3,012 tests passed. The read selection
passed 334/342 steps across 76 histories. All eight differences
were count trials. On both paths encryptionInformation returned
6371205 instead of 323. The sampleId, fields and mirrored cases
succeeded. Only fields had an independent ignore prediction. It
matched twice. Every control passed, as did all 97 primary steps
in the stable selection. Its four separate comparisons still failed.

**Strict API write fields**
(`9211682348d1470a`, 12,355 histories, 4,375 rules, 2,170 documents).
Both manifest exports agreed. The offline checks passed 3,015 tests.
All 332 steps passed in the 62 strict write histories. Both inline
forms and all 18 additional sequence trials preserved the original
row on rejection and produced the specified final documents after
the control write. The read selection repeated its eight count
differences in 342 steps. The stable selection passed 97/97 primary
steps with the same four separate differences.

**Calendar and arithmetic audit**
The [full audit](validation/README.md#calendar-and-arithmetic) at
`b794b63688` gives a verdict for every step. MongoDB passed 116,037 of
116,799 steps. Of 762 failed steps, 468 matched another prediction,
52 matched neither and 242 had one prediction. The private C suites
passed 664/718 programs. Later focused runs remain separate.

**Strict API catalog fields**
(`4a72c9284015b973`, 12,403 histories, 4,378 rules, 2,170 documents).
The two exports agreed. All 3,018 tests passed. The catalog selection
passed 296/296 steps in 48 histories, including both index images
and both time series spans for the applicable variants. The write
selection passed 332/332 steps. The read selection repeated the
same eight count discrepancies in 342 steps. The original stable
selection passed all 97 primary steps with four separate differences.

**Strict API encrypted fields**
(`1f7be0feab3d3a8d`, 12,421 histories, 4,384 rules, 2,170 documents).
Both exports agreed and 3,021 offline tests passed. MongoDB passed
93/99 steps in 18 encrypted schema histories. When one state name
was present without the required array, both paths reported 323
instead of 40414. All six matched the separate API-first prediction.
All catalog observations passed. The ordinary catalog selection
passed 296/296 steps and the stable selection passed all 97 primary
steps with its four separate differences.

**Strict API continuations and evidence**
(`7cff709293e26ea1`, 12,425 histories, 4,387 rules, 2,170 documents).
The exports agreed. A first C run tried to encode the cursor ID
before the opening result was available and left 12 steps unchecked.
The registered live cursor adapter now resolves both requests on the
original client. The corrected runner passed 3,029 offline tests and
gave a verdict on all 22 cursor steps, 14 passing. Both fields yielded
a cursor on the wire and success in C. Reuse of the original handle
failed on both paths. The raw replies gave code 43. All independent
reads passed.

Across the five strict field selections, 1,069 of 1,091 steps passed
in 208 histories. All eight independent comparisons matched. These
do not change the 22 primary failures. The stable selection passed
97/97 primary steps with the existing four differences. The audit
checks trial and control positions against the declaration inventory
and tracks 51 descendants separately.

**Matched API settings and exhausted cursors**
(`ed8da94590d88c25`, 12,465 histories, 4,390 rules, 2,171 documents).
The exports agreed. An offline total initially included the extra
control family in the strict field subset. After separating those
positions all 3,032 offline tests passed. All 234 control steps passed
in 40 histories. Both single-row and larger batches produced the
required cursor identities and exact results under matched API
settings. Reuse after closure returned 43. The strict metadata
selection still had eight differences in 22 steps. The stable
selection passed 97 primary steps with four separate differences.

**Independent continuation and exhaustion comparisons**
(`4f77af8c16e3427a`, 12,465 histories, 4,393 rules, 2,171 documents).
Both exports agreed and 3,034 offline tests passed. All eight
new comparisons matched. For each field, the first continuation
returned both remaining rows and a zero ID, then reuse of the
original ID returned 43. The primary requirements still failed on
both calls on both paths. The five field selections repeated their
22 failures in 1,091 steps, now with 16 separate matches. All
234 control steps and 97 stable primary steps passed. The four
separate differences in the stable selection remain.

**Stable read and listing options**
(`6bfb3a425265898f`, 12,553 histories, 4,397 rules, 2,171 documents).
The exports agreed and 3,038 tests passed. The 42 single-option
cases and two combined reads passed in both raw and C form, for
408/408 steps in 88 histories. The output cases confirmed the empty
destination before the second copy. Cursor controls passed all
234 steps. The existing read and cursor trials repeated their
16 differences and ten independent matches. The stable selection
passed 97/97 primary steps with four separate differences.

**Stable write options**
(`7eb24b2f92ca7f3c`, 12,776 histories, 4,401 rules, 2,171 documents).
Both exports agreed and 3,042 tests passed. The two inline paths
each covered 81 declarations and the raw sequence path covered 61.
All 973 steps passed in 223 histories. The separate update and
delete cases checked all four shared bulk field spellings in each
operation. All 408 stable read steps and all 332 write exclusion
steps passed. The 97 primary stable checks passed with the same
four separate differences.

**Stable catalog options**
(`cc6977d9d00641a5`, 12,842 histories, 4,405 rules, 2,171 documents).
Strict version one now covers validator levels and actions, repairs,
view changes and stored collation including inheritance by an index.
The 33 wire histories and 33 C histories passed 373/373 steps on
MongoDB 8.0.38. The accompanying read, write and catalog rejection
suites passed 1,677/1,677. The stable suite passed its 97 release
steps and retained all four differences with public requirements.
All 3,045 offline tests passed. No Mako run.

**Stable index changes**
(`a1da3a7592a51c7d`, 12,862 histories, 4,409 rules, 2,171 documents).
Both paths check the index catalog, surviving data, hide, repeated
hide, unhide, TTL conversion, duration, selectors and commit quorums.
All 170 steps passed across the 20 histories plus replica initiation
on MongoDB 8.0.38. Catalog checks passed 669/669. All 8 prior cursor
failures recur, with 8/8 alternate checks matching. The 97 stable
steps retain the four public differences. All 3,048 offline tests
passed. No Mako run.

**Stable storage options**
(`703f4c4b529f6772`, 12,872 histories, 4,415 rules, 2,172 documents).
Check public and bucket catalogs, custom rounding, changes of time
granularity, collection expiration, named clustered indexes and capped
retention. Capped setup is unversioned because size is excluded.
All 104 new steps passed on MongoDB 8.0.38, alongside 543 catalog and
index steps and 97 stable steps with the same four public differences.
All 3,051 offline tests passed. No Mako run.

**Stable declaration evidence**
(`703f4c4b529f6772`, 12,872 histories, 4,415 rules, 2,172 documents).
The new audit records successful strict command candidates separately
for inline commands, named sequences and required C events. Shared
generic arguments and overlapping command fields are distinguished.
Reconciliation checks inventory, repeated failures and operation tags.
The optional local check recomputes manifest digests and site selections.
All 3,056 offline tests and 2,028 focused acceptance steps passed.
The cursor exclusions retain eight failures and eight alternate matches.
The stable suite passed 97 steps with four public differences.
This is a structural bound pending a complete deployment audit. No Mako run.

**Stable plans, cursor disposal and change streams**
(`db0cc96a48ffe05d`, 12,892 histories, 4,422 rules, 2,175 documents).
Check strict explain verbosity, mixed live and retired handles, empty
stream batches, expanded-event exclusion and continuation time limits.
The first C attempt could not encode unresolved handles. Registering
these histories for deferred calls preserves the original predicates.
The complete rerun passed all 90 plan and disposal steps and all 50
stream steps including replica initiation. Another 812 control, read
and index steps passed. The eight cursor differences retain 8/8
alternate matches. The stable suite passed 97 steps with four public
differences. All 3,068 offline tests passed. The runner distinguishes
a private MongoDB exit from a readiness timeout without adding logs to
verdicts. No Mako run.

**Stable hello requests**
(`8630ac0c790131c9`, 12,910 histories, 4,426 rules, 2,175 documents).
Check all 16 stable hello declarations on the wire and 11 in ordinary
C events. Metadata, the internal range and a speculative marker have
wire evidence only. The first offline run exposed a stale compressor
inventory assertion. The corrected gate checks both empty offers and
passed 3,072 tests. MongoDB passed all 48 new steps, 83 declaration
steps and 140 stream and cursor steps. The older hello suite passed
75/76 with the repeated-metadata error matching its alternative.
No Mako run.

**Stable exchange declarations**
(`7b8298f98d0fdc9d`, 12,916 histories, 4,430 rules, 2,176 documents).
The aggregate IDL marks exchange stable and internal, while its reply
comment calls it unstable. Both strict producer calls passed the
explicit field reading. Neither matched the separate exclusion check.
Both ordinary C and wire requests follow the release test's external
restriction and project the expected data after omission. All 26 new
steps and 271 existing steps passed on MongoDB 8.0.38. All 3,075
offline tests passed. The report flags internal evidence. No Mako run.

**Stable session selectors**
(`6e3205462451a887`, 12,926 histories, 4,432 rules, 2,176 documents).
Wire and C cases use the parent UUID bound by the unversioned setup.
Check the two accepted child refresh forms, the orphan number,
termination restricted to a parent and data after each rejection.
MongoDB passed all 82 steps including replica initiation, plus 809
session, 26 exchange and 48 hello steps. The two exchange alternatives
still differ. All 3,077 offline tests passed. No Mako run.

**Strict transaction recovery**
(`ef136defc8925db2`, 12,934 histories, 4,434 rules, 2,176 documents).
Check commit and abort through a single-shard router for parent and
child identities. For a configured C client require the latest recovery
token, the original router and succeeded events paired by request ID.
The acceptance report distinguishes opaque C tokens from a verified
shard field on the wire. All 82 new steps including deployment setup
and 2,286 accompanying steps passed on MongoDB 8.0.38. All 3,079
offline tests passed. No Mako run.

**Stable fields with restricted use**
(`cefc23decf91b49b`, 12,942 histories, 4,437 rules, 2,176 documents).
Added explicit strict controls for both Boolean values of `create.temp`
and for an unprepared commit with a timestamp. The tests check absence
or visibility after each failure and successful use with the field omitted.
MongoDB passed all 61 restriction steps, 240 prepared transaction steps,
82 session steps, 82 routed transaction steps and 26 exchange steps.
The two separate exchange interpretations remain unresolved. All 3,081
offline checks passed. No Mako validation ran.

**Shared stable arguments**
(`afd4467aeb48ec8b`, 12,965 histories, 4,442 rules, 2,177 documents).
Covered the strict API envelope, operation identifiers, comments, limits,
read preference, logical clocks, read and write concerns, retry receipts
and transaction statement identifiers. The shared identifier has its own
read and commit cases, separate from the local find-and-modify field.
All 3,086 offline checks passed. MongoDB passed the new 106 steps and
all 341 restriction, routed transaction and retry receipt steps. It
passed 160 of 161 metadata steps. The existing replication argument
case matched the separate prediction. No Mako validation ran.

**Stable declaration dispositions**
(`afd4467aeb48ec8b`, 12,965 histories, 4,442 rules, 2,177 documents).
Reconcile each of 232 command-local fields and 20 generic arguments
against the frozen programs. Require a planned strict success for
212 local and 20 generic declarations. The remaining 20 local
declarations have explicit restrictions with trial, paired control
and full history verdicts. A prepared control supplies no strict
credit. All 3,090 offline checks passed. MongoDB passed all 331 steps
for shared options, restrictions, sessions and routed transactions.
Of 99 encrypted-field steps, 93 passed. All six failures matched
the separate error ordering. No Mako validation ran.

**Decimal remainders and resharding decisions**
(`14e9b7963bada94d`, 12,974 histories, 4,450 rules, 2,181 documents).
The remainder histories require Decimal128 values over 57 pairs with
nonfinite operands and test both lazy and selected branches with zero
divisors. An early run of the raw and C programs reused a collection.
Three inserts failed and eight checks did not run. Give each program
its own database before checking its results. Register the decision
suite explicitly in the runner. Keep the original resharding schedules,
add a separate wait for the clone timestamp and require the exact
decision reply on the original connection before checking later state.

All 3,098 offline tests passed. MongoDB 8.0.38 matched 22/22 remainder,
153/153 decision and 378/378 field steps. The other arithmetic checks
remained at 270/284 numeric, 855/1,053 plan and 58/60 rounding steps.
The alternative requirements matched 75/75 plan and 2/20 boundary
checks. The zero divisor and result width differences remain open.
No Mako validation.

**Routed C transaction fields**
(`ed25e98113ae2f5b`, 12,980 histories, 4,451 rules, 2,181 documents).
Keep the pair with an opaque recovery token. Add strict C transactions
at local, majority and snapshot read concern with commit and abort.
Check the database and signed cluster time on started events, the level
only on the first insert and the config shard recovery token from the
body replies through the final command.

All 3,099 offline tests passed. MongoDB 8.0.38 and libmongoc 2.6.1
matched all 196 transaction, 106 shared argument, 82 session and 61
restriction steps. No Mako validation.

**GridFS array indices in the private C model**
(`24df54eede7f5b08`, 12,981 histories, 4,452 rules, 2,181 documents).
Use the same three projected file ids and peer script for the public
requirement and the C release prediction. A loopback observer checks
all three ObjectIds and their repeated index zero in both delete
requests and both monitoring events. It cannot encode or repair a
message. The ordinary BSON check still rejects the duplicate indices.

All 3,102 offline tests passed. The private libmongoc 2.6.1 run passed
665/719 programs across 31 groups. The new prediction passed with one
handshake and seven requests. The 54 public differences remain in the
result. No MongoDB or Mako server is part of this private check.

**Public and private C driver comparisons**
(`24df54eede7f5b08`, 12,981 histories, 4,452 rules, 2,181 documents).
Bind every private program to its recorded digest and failure sites.
Check the calls, greeting and peer scripts before comparing verdicts.
Distinguish additional replies, a changed deadline unit, control URIs
and the separate predictions for excluded inputs. No passed control
supplies results to calls blocked by a missing handle.

All 3,107 offline tests passed. The private release run passed 665/719
programs. The older audit at `b794b63688` reproduced 55 pairs, 22
excluded fixtures, 32 handle controls and two context controls. It left
the public three-file GridFS failure unpaired. The current compiler
also binds its new counterpart. No Mako validation.

**Master key field checks and callback retries**
(`dda5fb4a3157a48d`, 12,997 histories, 4,455 rules, 2,183 documents).
Use the AWS provider parser with the default and a named provider,
fixed labels, a private replica and a callback which always refuses
transport. Test the empty master key, both missing fields, both wrong
types and an extra field. Require no callback during a parse failure.
Two well-typed controls per provider use the C fixture key and a
loopback endpoint. Require one invocation and three retries. Check the
error source, command silence, absent id and empty majority readback.

All 3,111 offline tests passed. MongoDB 8.0.38 with libmongoc 2.6.1
matched all 6,756 steps in 464 queryable encryption histories and
714 steps in 84 key vault histories. Two more published examples have
separate controls. The region control changes the key and endpoint.
The source cases retain their prerequisites. No real credentials,
external KMS, query analysis service or Mako validation.

**Observe donor range deletion through a command deadline**
(`0f8062ba235ddc1a`, 12,998 histories, 4,458 rules, 2,188 documents).
Keep the schedule that changes the delay immediately after ownership
moves. A second schedule reads the deletion record for the bound
collection. Wait for the pending flag to disappear, then require
a server deadline error, the identical migration UUID and four
remaining orphans. Check the donor clock on both sides of the
original delay and require the task to disappear before the longer
delay elapses. No change to the socket timeout or the earlier verdicts.

All 3,115 offline tests passed. MongoDB 8.0.38 matched all 77 steps
in the selected two-shard setup and `dedicated_auto_watched`. The
59-step application history reached final conversion and verified
data on the recipient. No Mako validation.

**Query statistics diagnostics on a sampled standalone**
(`54043ddaaa63a36e`, 13,004 histories, 4,462 rules, 2,189 documents).
Give the previously uncited Atlas logging page a direct observation
for its record and redaction examples. Use the release component
controls on six fresh private servers. Read the two shapes, each with
the required identifier treatment and literal placeholder. Check the
global log buffer against the complete file. A truncated entry must
identify its complete record. The Atlas UI remains outside this model.

All 3,120 offline tests passed. MongoDB 8.0.38 passed 96/96 primary
steps in ten histories. All six logging modes passed. The twelve
independent checks of the manual timestamp example still disagreed,
giving the selection a public difference. No Mako validation.

**Query statistics with one or both privileges**
(`4dfad905792a37ad`, 13,014 histories, 4,468 rules, 2,189 documents).
Run each combination of five grant sets and two identifier treatments
on a separate authenticated server. Verify the principal and grants,
then use a false final match to exclude sampled rows. Check the stage
page and privilege catalog independently on the two calls with only
the transformed read action. Keep all six earlier histories.

All 3,124 offline tests passed. MongoDB 8.0.38 matched 94/96 steps
and 14/16 histories. The ordinary request with only queryStatsRead
failed its admission check. With only queryStatsReadTransformed the
ordinary request matched the denial and the transformed request
matched the separate admission check. Neither source predicts this
whole matrix. No account payloads were retained. No Mako validation.

**Empty code point searches at a boundary**
(`20cb2963a3a84520`, 13,016 histories, 4,471 rules, 2,189 documents).
For an empty needle at the last code point boundary or equal start
and end, compare the closed interval extension to a search requiring
a code point at the start. Keep the empty input example. Check the
release slice equivalence separately at seven positions and require
the original data after a disagreement.

All 3,126 offline tests passed. MongoDB 8.0.38 passed 169/175 steps
in the text selection. Both slice histories passed. All six direct
endpoint searches disagreed with the closed interval extension and
matched the alternate prediction across the complete raw and C rows.
The other six independent public examples still differed. No unchecked
steps. No Mako validation.

**Mixed numeric axes in $densify**
(`508055b8b6eba7ea`, 13,034 histories, 4,475 rules, 2,190 documents).
Extend the grid model to the release Decimal128 and binary64 cases.
Preserve originals while checking type changes, repeated additions,
a fine-grained prefix, a 22-place step and the explicit bounds
error in the raw reply and C error. Fix the report's overlap between
the format matrix and its underlying Sunday week parsing rules. Keep
both rule IDs at each position.

All 3,133 offline tests passed. MongoDB 8.0.38 matched 151/155 steps
and 41/45 histories in the gap suite. All 18 new histories passed.
The four existing occupied partition cases still generated an extra
row. Five separate public checks differed. No unchecked steps.
No Mako validation.

**Local checks for Azure and Google Cloud key settings**
(`b4b14ee958f835b9`, 13,076 histories, 4,477 rules, 2,192 documents).
Use the pinned C and libmongocrypt accessToken paths to check Azure
and Google Cloud provider declarations with fixed labels. The adapter
accepts only the specified placeholders and the loopback endpoint.
It declines every stream before opening it. Each named or default
provider is tested with missing, mistyped, extra and complete fields.
The complete cases exercise both version forms.

All 3,135 offline tests passed. MongoDB 8.0.38 with the real C driver
passed 548/548 queryable histories and 7,638 steps, then 84/84 vault
histories and 714 steps. All 34 invalid inputs failed before transport.
Each of the eight complete inputs produced exactly four callbacks.
No keys were written and no external provider was used. No Mako validation.

**Fixed-size sampling across multiple batches**
(`1a551f54447a5ed8`, 13,097 histories, 4,479 rules, 2,193 documents).
Check membership, size and uniqueness across cursor pages. Track
indices in the ground input per draw, including interleaved cursors
on the same collection with an empty initial batch. Check monitored
getMore events and drained results on the C path. Share continuation
scheduling with catalog enumeration while preserving its predicate.

All 3,141 offline tests passed. After correcting the selection name
to index-options, MongoDB 8.0.38 passed all 97 index option steps and
137/138 sample steps. All 21 new draws passed. Positive fractional
size still disagrees with the integer requirement. The separate
minimum-one rule disagrees with the release zero example. No unchecked
steps. No Mako validation.

**Sampling plans and repeated draws**
(`40c3ad966d73353f`, 13,111 histories, 4,487 rules, 2,195 documents).
All 3,149 offline checks passed after placing the transactional cases
after replica-set startup. MongoDB passed 68/70 sample plan checks.
Both 50-of-1,000 explanations disagreed with the strict manual boundary.
The transactional and C draws and the final data checks still passed.
Sampling passed 341/342 including both 100-draw series and their
independent coverage checks. The fractional size disagreement remains.
All 97 index option controls passed.

**Sampling across two shards**
(`4a86338aff5c17fd`, 13,113 histories, 4,491 rules, 2,197 documents).
All 3,152 offline tests passed. The two-shard sample selection passed
97/97 steps including direct observations, cross-owner and exhaustive
draws, cursor continuations and an invalid request. The independent
percentile controls passed all 296 steps on the same layout.

**Sampling from a view**
(`9ffedaca7008fbe5`, 13,119 histories, 4,497 rules, 2,198 documents).
All 3,155 offline checks passed. MongoDB passed 54/60 view steps.
All six initial explanations matched the independent optimized
interpretation. All checks with a selective view filter passed,
as did both draws and the data readback in every history. The
separate 68/70 plan and 341/342 sampling results repeated the
threshold and fractional-size differences.

**Sampling plans on each owner**
(`9998285406b2c770`, 13,119 histories, 4,499 rules, 2,198 documents).
Before the separate lookup counter index change, all 3,157 offline
checks passed. The shard selection passed 107/117 steps. All ten
explanations failed the document-stage shape check. This leaves
local plan selection unresolved. Every merged draw and readback
passed. The view controls passed 54/60, with all six separate
predictions matching. Percentile controls passed 296/296.
After classifying lookup participant counters separately, 21
focused report and shard tests passed.

**Strict field audit**
At `445b660fe1`, all 58 selections account for 12,425 histories
and 4,387 rules. MongoDB passed 117,809 of 118,612 steps.
The private C model passed 664 of 718 programs. All failed
positions are indexed. Preserve the two earlier attempts with
21 and 34 unexamined steps separately. Rebuilding the findings,
option and field reports from the complete audit reproduced
all three files byte for byte.

**Stable declaration audit**
At `8cfc376e2c`, 58 selections account for 12,965 histories
and 4,442 rules. MongoDB passed 120,583 of 121,383 steps and
the private C driver passed 664 of 718 programs. All failures
have a topic in the index. The strict acceptance projections
match the frozen histories. Four regenerated reports matched
byte for byte. Preserve the first attempt with 52 unchecked
steps separately.

**Strict statement IDs through libmongoc**
(`6b196220b8c3c8fd`, 13,125 histories, 4,500 rules, 2,198 documents).
All 3,159 offline checks passed. The strict transaction selection
passed 310/310 MongoDB steps on the private router. The monitored
C read carried an int32 statement number only in the explicit case
for every level and both outcomes. All 106 shared-argument checks
passed.

**Shard sample limits and draw sizes**
(`0f7094c0dbeb0077`, 13,125 histories, 4,500 rules, 2,200 documents).
All 3,160 offline checks passed. A split pipeline can carry
one trailing integer limit. Check it against the size of the
requested draw and the local sample. The sharded selection passed
115/117 steps, including 15 of 200 on each shard. Both 10-of-200
explanations disagreed with the manual's strict threshold. The
68/70 unsharded results reproduced the same threshold disagreement.
The view selection again passed 54/60 with all six separate
predictions matching.

**Command outcomes and monitored events**
The new command index at `8cfc376e2c` reconciles 57,919 raw
positions and 32,148 required C events on 161 command pages.
It distinguishes the 20 active names without a passing C event
from the three removed commands. New audits include the first
passing event position. At `0f7094c0dbeb0077` all 3,164 offline
tests passed. Live checks repeated 106/106 shared arguments,
310/310 transaction and 115/117 sharded sample steps.

**C events on standalone administration**
(`e0ca32a3a87f3cff`, 13,130 histories, 4,505 rules, 2,200 documents).
All 3,167 offline checks and all 29 new live steps passed. Require
strict API rejection and successful unversioned administration for
getLog, setParameter, shardingState and top. Check the parameter
restoration and both namespaces. Strict transaction controls passed
310/310 steps.

**C commands on the initialized replica member**
(`4726f05b6dacd70f`, 13,132 histories, 4,507 rules, 2,200 documents).
The public repeated-initialization test pins 23 / AlreadyInitialized.
Both paths also cover idle catch-up, maintenance on and off, and
synchronization from self. Check configuration, member state, hello
and a majority write after each, then all six rows. The adapter
resolves the two deployment addresses only on the registered client
schedule. Initial offline grouping and unresolved-address failures
were corrected before crediting any client result. The rebuilt run
passed 3,170 offline tests. MongoDB passed 64/64 monitored replica,
135/135 topology (including both controls) and 29/29 monitored
administration steps. The selections overlap.

**Community audit commands through a C client**
(`9dd3c5d44c762f40`, 13,133 histories, 4,508 rules, 2,200 documents).
Require an empty module array and absence from the catalog before
and after all three calls. Check the individual C started events,
code 59 in each error channel and the CommandNotFound name. This
records Community rejection only. No Enterprise behavior is inferred.
The rebuilt snapshot passed 3,171 offline tests, all 23 MongoDB
audit, 99 failpoint, 29 standalone administration and 64 replica
steps. These timing repeats leave the earlier observation intact.

**Router administration from a C application**
(`ef81553fed45a5dd`, 13,135 histories, 4,510 rules, 2,200 documents).
The ordinary client covers eight requests with inapplicable scope
or targets. A separate strict V1 client requires APIStrictError
for seven commands. Preserve both rows and, for ordinary requests,
the original shard listing. Lock down the absent removal target
and exact programs. The rebuilt run passed 3,173 offline tests and
58/58 router, 64/64 replica, 29/29 standalone administration and
23/23 Community audit steps on MongoDB.

**Private driver and command audit of fabe32b8c7**
(`24df54eede7f5b08`, 12,981 histories, 4,452 rules).
The [58 selections](validation/README.md#private-driver-profiles-and-command-evidence)
passed 120,798/121,597 MongoDB steps and 665/719 private C programs.
Every MongoDB step has a verdict. Of 799 failures, 500 matched a
separate expectation, 52 matched neither and 247 had no second check.
Both prepared fsync deadlines elapsed again. The 54 failed private
C programs each have a passing release control. Retain both verdicts.

Recompiled all 12,981 history digests, the strict field projection
and the complete command evidence for 11,695 public programs and
local calls. Count repeated deployment setup when reconciling copies.
All six indexes regenerated byte for byte. The preceding audit had
195 local and 13 shared strict declarations passing on both paths.
This revision has 197 and 16. Required C events cover 138 active pages.

**Two C connections around a pending insert**
(`ed8e6c9792cf5740`, 13,136 histories, 4,511 rules, 2,200 documents).
A locked deployment, tagged private write and two active operation
views precede cancellation. Omit any literal operation identifier.
Require the database-scope rejection, interrupted result through
the correct channel, absence of the row, unlock and later write.
Both the compiler and dispatcher reject a changed schedule.
All 3,176 offline checks passed. MongoDB passed all 24 interruption,
58 router, 64 replica, 23 audit and 29 standalone administration
steps. Both paths saw their own applications' operations.

**Explicit X.509 command events**
(`8bad3a5a96030f64`, 13,138 histories, 4,512 rules, 2,200 documents).
Use the registered local test subject and fresh TLS connections
for explicit and inferred authentication. Check redaction of the
entire monitored body alongside the returned identity, the read
role, denied insert, logout, anonymous state and subsequent denial.
Both failures require code 13 through the C and BSON channels.
The snapshot passed 3,178 offline tests and 138/138 X.509, 24/24
interruption, 58/58 router, 64/64 replica, 29/29 standalone
administration and 23/23 Community audit steps on MongoDB.

**Require all 158 scheduled C event names**
(`8bad3a5a96030f64`, 13,138 histories, 4,512 rules, 2,200 documents).
The structural matrix now fails if any active page would lack a
mandatory C started event even with every scheduled step passing.
Check each referenced history, step and event, including the
empty authenticate body. The five focused offline checks passed.
This is a condition on compiled programs. The separate target audit
must establish actual passing events and cannot credit optional
events, hidden fields or success just from a name.

**Remainder expressions in find projections**
(`8f059772f3faa7c0`, 13,144 histories, 4,515 rules, 2,200 documents).
Use the published find projection test for thirteen nonzero pairs,
six placements of nonfinite doubles and the three same-type zero
divisors. Require BSON widths, projected keys and original operands.
On C errors tie the two allowed numbers to the corresponding BSON
reply. These three cases provide no new decimal error number.
The snapshot passed 3,181 offline tests and MongoDB passed all
32 find remainder, 22 aggregation remainder and 193 projection steps.

**Computed find fields, variable scope and batches**
(`6cb7d43208f4dcce`, 13,150 histories, 4,518 rules, 2,200 documents).
The manual projection examples exercise status, area, name and
award expressions with fixed inputs. Share variables between the
filter and projection, distinguish local shadowing and repeat with
new constants. Check every batch or mandatory getMore event and
the original documents. MongoDB passed 25/25 computed projection,
32/32 remainder and 193/193 path steps after 3,184 offline tests.

**Computed findAndModify images**
(`f95c5e18e4e27cc9`, 13,152 histories, 4,520 rules, 2,200 documents).
Use the command bindings in projection and pipeline evaluation.
Check a conflicting path before any change, updates, replacements,
removal, no match and both upsert image choices. Each operation
is followed by a read of all stored rows. The server returned
a null image for both an unmatched deletion and a default upsert,
with the different required status and stored state.
All 3,186 offline tests passed. MongoDB passed 42/42 modification,
25/25 computed find, 32/32 remainder and 193/193 path steps.

**Find projections across expression names**
(`a4f0e623e0305246`, 13,454 histories, 4,522 rules, 2,200 documents).
Exercise 151 expression names as computed fields, including a
nested array slice and a published hashed vector. The C collection
helper and raw request each check the projected value and unmodified
input. The remaining names need match syntax, index metadata or
the separate vector search spelling decision. All 3,189 offline
checks passed. MongoDB matched all 906 projection, 42 modification,
25 computed cursor and 32 remainder steps. One representative per
name supplies no general operand-domain guarantee.

**Block options and server deadlines**
(`3e1fb5afec0ebfbe`, 13,457 histories, 4,524 rules, 2,202 documents).
Pin two release tests for connection blocks. The affected hello rejects
both missing and negative block times. An insert with a shorter server
deadline returns code 50, leaves the collection empty and permits a
later insert. All three new histories pass. The private suite checked
113/114 steps successfully. An older injected insert measured 79.730700
ms against its 80 ms minimum. Retain that violation. Both projection
selections pass 906/906 and 42/42. All 3,191 offline tests pass.

**Invalid expression operands in find**
(`cd83d5de3658f00a`, 14,315 histories, 4,526 rules, 2,202 documents).
Apply 429 paired restrictions in ordinary projections. Of those,
185 have a single error number, 44 permit a finite set and 200 need
a command error with a positive code. Require the C error to equal
the reply code. MongoDB passed 3,426/3,432 steps and both paths passed
426 pairs. The same zone, zero and year-width inputs to `$dateFromString`
produced results on both paths. All reads after those comparisons
passed. Combined operator checks pass 12,772/12,784 steps with four
independent mismatches. The separate ordinary expression and computed
image controls pass 906/906 and 42/42. All 3,193 offline tests pass.

**Sampling audit**
All 58 selections at `3e1693118e` covered 13,119 histories.
MongoDB passed 122,795 of 123,616 steps. The private driver passed
665 of 719 programs. All 821 failed steps and 54 failed programs have
topics. Recompiling the frozen histories and the deployment schedules
reproduced the complete command evidence. Six indexes and the published
assertion counts regenerated byte for byte. Preserve the original
split stage failures separately from the later focused correction.

**Expressions on update and removal images**
(`62948053c60465f9`, 14,617 histories, 4,528 rules, 2,202 documents).
Project the same 151 expressions through the original update,
updated and removed images. An initially absent marker is distinct
from the stored first value. Compare every read after modification.
The raw and C selections passed all 2,114 new steps and all 42
computed image controls. The three find date inputs still differ
on both paths, leaving 3,426/3,432 steps passing. All 114 private
controls passed on this repeat. All 3,195 offline tests passed.

**Matched positions and first array elements on modification**
(`b5b248e60fcdc084`, 14,625 histories, 4,531 rules, 2,203 documents).
Pin the release test for SERVER-6865. Three array predicates select
the old or deleted element. Requesting the new positional image
requires an error and unchanged data. The first remaining element
after a pop is independent of the query. An empty array persists
in storage and is omitted by the element projection. All 3,197
offline tests and the three live selections passed with 56/56,
42/42 and 2,114/2,114 steps.

**Text scores on selected images**
(`4ce00711fa72b533`, 14,629 histories, 4,533 rules, 2,204 documents).
Use the two published text-search winners and exact scores on
unsharded nonretryable modifications. Verify metadata order and
score projection independently, including update pipelines and
full reads of storage. All 3,199 offline tests, 40 text image
steps and 56 array and 42 computed controls passed. The separate
text-search selection passed 88/88 release steps. Both independent
public predictions on the disjunction still differed.

**Index metadata across projection modes**
(`6b88f247cd69370f`, 14,633 histories, 4,536 rules, 2,204 documents).
Run six projections on the published three documents in both
commands, with a compound key and with a scan. Require the returned
key order, exact ordinary fields and complete omission on a scan.
All 58 metadata steps passed along with all 40 text and 56 array
image steps. The offline gate passed all 3,201 tests.

**Comparison rules on projected images**
(`8c5f6fca58e8be39`, 14,645 histories, 4,538 rules, 2,205 documents).
Use each terminal comparison example on find and both update
images. Carry collection defaults into C predictions and require
omission on the wire for inherited comparison, then check explicit
overrides and the stored values. The 200 new MongoDB steps passed.
The existing collation selection passed 2,996/2,996 and the index
metadata and array controls passed 58/58 and 56/56. All 3,203
offline tests passed.

**Collated positions and tied array sort keys**
(`2d576c3a783e6946`, 14,651 histories, 4,542 rules, 2,205 documents).
Use the published English arrays for explicit, overriding and
inherited comparisons. Check the selected position, missing sort
inputs, the deletion image and spelling. Exactly four of 24
permutations preserve both equivalence classes. The six new
histories passed 70/70 steps. The projected collation and existing
controls passed 200/200 and 2,996/2,996. The offline gate passed
all 3,205 tests.

**Classifying commands before query analysis**
(`118a99f9ffedf73c`, 14,652 histories, 4,543 rules, 2,206 documents).
A pinned libmongocrypt 1.21.3 context passes ping through unchanged,
rejects killOp at initialization and accepts another ping. A separate
listener saw no database connection. Count these calls separately
from public C driver operations, events and MongoDB commands.
293 conditional cases now have 137 explicit controls. The 48 server
controls use 39 histories. 34 cases have neither. Keep the original
provider and query analysis gates.
All 3,207 offline tests and all focused steps passed on MongoDB
8.0.38 and libmongoc 2.6.1 (7,645 queryable, 714 key vault and
70 array collation). No Mako run.

**Required C event audit**
The frozen `5b437416fe` run on MongoDB 8.0.38 and libmongoc 2.6.1
passed 3,178 offline tests, 123,104 of 123,917 MongoDB steps and
665 of 719 private C programs. All 4,512 rules were scheduled.
Rebuilding every command count from 13,138 histories and the reports
confirmed required C events on all 158 active commands. 154 have
success replies, shutdown has six clean exits and three Enterprise
audit successes remain unavailable. Preserve all disagreements and
the separate predictions. The seven derived indexes reproduced
byte for byte. No Mako run.

**Selecting data key providers without transport**
(`5ae191d57fc1a0ce`, 14,661 histories, 4,546 rules, 2,206 documents).
Nine provider contexts reach the expected service-wait state and
reject the unconfigured counterpart. A listening socket confirmed
no connection on all 21 direct library calls including classification.
All 3,209 offline tests and 7,699 queryable and 714 key vault steps
passed. Four separate base-name checks from the libmongocrypt header
disagreed with the full identifiers returned by 1.21.3. Keep the
independent results. 302 conditional cases have 146 explicit
controls. Another 48 have 39 server controls. 25 lack either.
No external KMS, automatic analysis or Mako run.

**Rotating generated keys by alias**
(`7c68474a7686f92b`, 14,673 histories, 4,549 rules, 2,206 documents).
Replay the twelve published nonempty filters on generated local
keys. Correlate each unordered bulk statement with its UUID, read
the full vault and reopen the encryption handle to decrypt data
from every key. Preserve the remote operation gates. 314 cases
have 158 explicit controls, 48 have 39 server controls and 13
lack either. Group the new histories before the dedicated write
concern profile to keep the existing deployment ordering invariant.
All 3,212 offline tests, 1,842 key vault steps and 70 array collation
steps passed on MongoDB 8.0.38 with libmongoc 2.6.1. No Mako run.

**Reading the source key before refusing a destination**
(`94368caf144ec8a1`, 14,676 histories, 4,552 rules, 2,206 documents).
Each of AWS, Azure and GCP performs a successful local key lookup
before four refused callback attempts at the fixed loopback address.
Require a stream error, no writes or bulk result, and a complete
unchanged read. No outside requests. Keep the original invalid
master key outcomes gated. 317 cases have 161 explicit controls
and 48 have 39 server controls. Ten lack either. All 3,214 offline
tests, 1,905 key vault steps and 70 array collation steps passed
on MongoDB 8.0.38 with libmongoc 2.6.1. No Mako run.

**Looking up keys before field encryption**
(`1d8418ad0b25db2d`, 14,686 histories, 4,555 rules, 2,207 documents).
All 375 conditional cases have a separate control. 327 cases
link to 171 explicit histories and 48 cases use 39 server histories.
The last ten compare the requested selector in a direct library
context and the same predicate in two independent MongoDB reads.
One read is empty and the other must select the original key. Stop
at the pending provider. No remote or automatic analysis credit.
All 3,217 offline tests, 7,809 queryable steps and 1,905 key vault
steps passed. The four separate base-name predictions still differ
on named providers. No Mako run.

**Checking repeated metadata and redacted greetings**
(`51f502a0be220447`, 14,687 histories, 4,557 rules, 2,207 documents).
A configured C client receives error 186 for repeated metadata.
A credential-free speculative marker hides both callback bodies
while the helper still returns the successful reply on the original
connection. All 3,218 offline tests passed. All 61 strict greeting,
106 shared option and 26 exchange steps passed. Both independent
predictions of an internal exchange rejection differed. No Mako run.

**Strict certificate application commands**
(`c8cd9a25442dbd95`, 14,691 histories, 4,559 rules, 2,207 documents).
The registered private certificate yields the same external subject
when named and inferred. Require authorized reads and an unchanged
connection number on strict wire and C paths. Verify a hidden C
login event and visible version options on the other commands.
All 3,220 offline tests and all focused steps passed (156 X.509,
61 strict greetings, 82 sessions and 310 transactions). No Mako run.

**External and internal exchange behavior**
(`7f286f6e9a64677a`, 14,695 histories, 4,561 rules, 2,207 documents).
Compare external range requests to the exact internal producers.
Omit exchange to check the resulting data and preserve the original
source. All eight external calls matched the narrower BadValue
prediction. The two separate internal rejection predictions still
differ. All 3,222 offline tests and 571 primary steps passed,
including 44 exchange steps, 61 greeting steps, 310 transaction
steps and 156 X.509 steps. No Mako run.

**Strict fields with a separate C control**
(`28b7056eff4ceee0`, 14,695 histories, 4,562 rules, 2,207 documents).
Reconstruct all 18 declarations with successful wire plans but no
corresponding visible C acceptance from six explicit comparisons.
Verify omission, rejection or redaction without granting extra field
credit. A failed planned C success stays in the acceptance table.
All 3,225 offline tests and 571 primary greeting, exchange,
transaction and certificate steps passed. Eight external precedence
checks matched and two internal alternatives differed. No Mako run.

**Expressions in two-stage updates**
(`4b29c765d731ffa8`, 14,997 histories, 4,564 rules, 2,207 documents).
Compute all 151 projection expressions on two inputs in update_many.
Check the old parent, a replaced scalar and a preserved sibling.
Require an exact copy by the second stage. Repeating only that stage
on one document must preserve stored array order and the random
draw. Check the third row and both counts. All 3,228 offline tests,
1,510 pipeline steps, 2,114 image steps and 906 projection steps
passed. No Mako run.

**Projections and modification images**
The 58 selections at `fee7328d7a` cover 14,651 histories.
MongoDB passed 130,089 of 130,907 steps. All steps have verdicts.
The private driver passed 665 of 719 programs. All 4,542 rules
were scheduled. Rebuilding the complete command evidence from
the frozen manifest and the recorded positions matched the audit.
Verified the seven indexes byte for byte. No Mako run.

**Expression predicates on reads and writes**
(`75cfebecb4ddf898`, 15,299 histories, 4,566 rules, 2,207 documents).
Calculate the reference on each document for all 151 expressions.
Read both selections. Update the two matching rows and delete their
complement. Check all data after each mutation and the exact
filters in C events. All 3,231 offline tests and all focused
steps passed, including 2,114 predicate, 1,510 update and 906
projection steps. No Mako run.

**Atomic updates with invalid expressions**
(`192e46320f9eab37`, 16,157 histories, 4,569 rules, 2,207 documents).
Apply all 429 restrictions to a second update stage. Preserve
the item code predicates and use a counter to detect any stored
prefix. All 3,234 offline tests and 1,510 valid pipeline steps
passed. The invalid update suite passed 3,420 of 3,432 steps and
the projection suite passed 3,426 of 3,432. MongoDB accepted the
two repeated zone cases and the short year on both paths. The
six follow-up reads saw a second update. No steps were skipped.
Keep the predicted errors and unchanged state. No Mako run.

**Zero divisor rejection and code identity**
(`f435baeb5754b9d4`, 16,157 histories, 4,571 rules, 2,208 documents).
Check the failure envelope on all 152 wire and 24 C command cases
independently of the two numerical predictions. All 176 rejections
matched, including same-call server error identity on the C path.
The primary code predicates still differ 64 times. All 3,236
offline tests and 22 remainder steps passed. Arithmetic plans
passed 855 of 1,053 and numeric checks passed 270 of 284. Every
step ran. No Mako run.

**Value and type at int32 overflow**
(`2e56d320efdd7fa1`, 16,157 histories, 4,575 rules, 2,208 documents).
Use integer quotient and remainder to determine overflow before
checking any reply. For the 37 positive cases the exact widened
result passed and the manual input width differed. For all 37
negative cases only the width prediction passed. Leave those value
failures in the primary results. Recover the operand read only for
the registered fixed projection after the first run skipped one
step. All 3,239 offline tests passed. The rerun had no missed
steps. Arithmetic plans passed 855 of 1,053, numeric 270 of 284
and rounding boundaries 58 of 60. No Mako run.

**BSON tags on directed rounding**
(`31e6ea60decdb5aa`, 16,157 histories, 4,579 rules, 2,208 documents).
Apply the public tag checks separately to each ceiling and floor
projection. The 124 wire and 24 C results all have their expected
tag. The 36 exact value predictions for decimal infinity still
differ. All 3,241 offline tests passed. The first run missed five
operand reads. On repeating with the registered independent reads
the three suites passed 855 of 1,053, 270 of 284 and 58 of 60 steps
with no missed steps. No Mako run.

**Independent date parsing predictions**
(`9fc64cc97c9ed247`, 16,157 histories, 4,586 rules, 2,208 documents).
Freeze separate predictions for redundant UTC markers and a short
year within a complete date. Check the projected value, update counts
and stored attempt counter on both interfaces. Each of the 24 original
rejections or unchanged-state predictions differed and each alternate
matched. Keep the original failures. The focused date constraints,
calendar inputs and operator constraints passed 48/72, 68/90 and
16,192/16,216 steps with no omissions. All 3,244 offline tests passed.
No Mako run.

**Sunday week and weekday input syntax**
(`df83ecd1ad811392`, 16,157 histories, 4,590 rules, 2,208 documents).
Separate a conversion fallback from a rejected format and require
the C cursor error document, code and empty rows on rejection.
All six week input cases failed their original requirements and
matched the independent syntax rejection. All 3,246 offline tests
passed. Date input, directives and calendar input passed 61/67,
256/272 and 68/90 steps without omissions. No Mako run.

**Time zones from each input document**
(`92c865a98cd9e5ce`, 16,199 histories, 4,592 rules, 2,208 documents).
Compare literal and per-document time zones across 21 operators.
Use three distinct valid values, then put an invalid name between
valid rows. Zone arguments passed 2,264 of 2,268 steps. All four
differences were Z as the time zone of dateFromString. The other
source reading matched exactly these four steps. Date input and
calendar input passed 61/67 and 68/90 steps. All 3,248 offline
tests passed and all live steps were checked. No Mako run.

**Multi updates with upsert**
(`39fff2252f38ae02`, 16,207 histories, 4,594 rules, 2,208 documents).
Check inserting, changing and no-op multi updates in two collections.
Retain per-item counts and global totals across cursor pages, summary
output and the C updateMany API. Use disjoint keys when unordered and
read each namespace between rounds. The CLI initially lacked the new
suite name. With it registered all 3,251 offline tests passed. MongoDB
passed all 101 new steps, all 35 bulk option steps and all 93 wire bulk
steps. No Mako run.

**Bulk insert message budgets**
(`492739c76fb4b098`, 16,211 histories, 4,596 rules, 2,208 documents).
Freeze combined BSON byte accounting and the pinned C guard
separately. The 1-byte excess case fits one C command where the
driver specification requires two. The equality and larger excess
controls, both namespace readbacks and global results passed. The
size suite passed 11/12 primary steps and all four C comparisons.
All 101 upsert and 35 option steps and 3,254 offline tests passed.
No Mako run.

**Reconciled conditional controls and strict visibility**
At `1c8e71e244` all 14,695 histories and 4,562 rules were scheduled.
All 3,225 offline tests passed. MongoDB passed 131,501/132,318 steps
with no missed steps. Two prepared fsync calls timed out. Independent
source comparisons matched 513 of the 817 failed positions. The private
C peer passed 665/719 programs. All 375 gated cases have passing local
controls and remain gated. Regenerated all seven indexes and checked
command evidence against the complete frozen export. No Mako run.

**Errors across two client bulk messages**
(`b56d376cc7ad72f4`, 16,219 histories, 4,598 rules, 2,209 documents).
Pin the driver CRUD prose tests. Check ordered stop, unordered
continuation, global exception keys and the two namespaces. At
the first item of batch two the driver returns error index two
and omits the result despite two stored writes. Both verbose and
summary calls match the release guard. The combined size suite
passed 42/45 primary steps and 6/6 separate comparisons. All 101
upsert and 27 error steps and all 3,257 offline tests passed.
No Mako run.

**Write count limits for the client bulk API**
(`e93fc5802f0fc4b5`, 16,221 histories, 4,601 rules, 2,209 documents).
Use the driver prose input at 100,001 inserts with a control at
100,000. Check hello limits, one generated leading ObjectId per
document, shared operation ID, results and a separate count.
All six steps passed. All 3,260 offline tests and 101 upsert
steps passed. Size and error controls retained three differences
in 45 steps with six matching release predictions. No Mako run.

**Large upsert result cursors**
(`ec2b7eb0ce2e70c1`, 16,224 histories, 4,604 rules, 2,209 documents).
Check two 8 MiB upsert IDs, the same cursor on getMore, both
monitored replies and merged verbose indexes. The first trial
on the 256 MiB cache aborted the transaction on a reported cache
overflow. Give each registered large transaction its own test
replica with a 1 GiB cache and retain the commit and abort
predictions. MongoDB passed all 38 page and transaction steps,
6 count steps and 101 multi-upsert steps. All 3,263 offline tests
passed. No Mako run.

**Errors on the bulk result cursor**
(`c23bbc30c67e376a`, 16,229 histories, 4,607 rules, 2,209 documents).
Cover CRUD prose cases 9, 22 and 23. Inject a command error on
getMore, require the driver to close the same cursor, and check
the surviving verbose results. A command error in the first batch
must prevent sending the last model. Correct the supplemental
suite registry after its first offline check failed. All 3,266
tests, 30 bulk fault, 38 page and 2,443 server fault steps passed.
No Mako run.

**Donor selection around a paused member**
(`d8a1889e4900faef`, 16,231 histories, 4,609 rules, 2,209 documents).
Both new histories passed. Request the other secondary while the
recipient is paused before or after the marker write and require
the primary on resumption and again after the next write. In the
existing voter case, step 29 again reported the requested secondary.
The later primary check passed. Keep the first prediction and record
502/503 chaining steps, no blocked or unchecked steps. All 3,268
tests, 38 bulk page and 30 bulk fault steps passed. No Mako run.

**Second batch and write concern failures**
(`57f9f5fe763f08ab`, 16,233 histories, 4,612 rules, 2,209 documents).
Cover CRUD prose 5, 18 and 21. Check a command error after a
successful first batch and write concern errors in both batches.
Check both monitored commands, merged results, and independently
count 100,000 or 100,001 matching documents. All 3,269 tests,
40 bulk fault and 6 count steps passed. No Mako run.

**Item errors before and across the split**
(`a4a0cce8876fef40`, 16,236 histories, 4,615 rules, 2,209 documents).
Cover CRUD prose cases 6 and 20. Check original item indexes for
100,001 attempted duplicates with both ordering modes. In an empty
collection retain the single success and 99,999 write errors when
the second command fails. Verify counts independently. All 3,272
offline tests, 14 count and 45 bulk fault steps passed. No Mako run.

**An insert too large for an empty message**
(`3a831cd92c84c654`, 16,238 histories, 4,616 rules, 2,209 documents).
Check two case 12 inputs independently. The driver refused a
48,000,000-byte field and a namespace suffix of the same length
without sending a bulk command. Empty collection, small insert
and readback checks passed. The size suite passed 52/55 primary
checks and 6/6 release comparisons. Retain the existing one-byte
and two missing-result differences. All 3,275 tests, 14 count
and 101 upsert steps passed. No Mako run.

**Errors before and after bulk execution begins**
(`d554cd7a78f51624`, 16,241 histories, 4,620 rules, 2,209 documents).
The C builder rejects the replacement in prose case 19 during
append. Verify all 100,000 earlier appends and the absence of
stored data after disposal. Test partial results separately by
placing an overlong document or namespace after the full batch.
Both retained the 100,000 inserts. After refreshing source bounds,
all 3,277 tests, 266 handle and 14 count steps passed. The size
suite passed 58/61 with the same three failures and all six
independent release predictions matched. No Mako run.

**Acknowledgment across multiple messages**
(`a406c1b56529eec6`, 16,243 histories, 4,624 rules, 2,209 documents).
Check CRUD prose cases 4 and 15. Three large inserts used two
messages with a single operation ID. Both unordered messages
retained w zero and a subsequent countDocuments saw three rows.
The handle reported the corresponding acknowledgment mode and
returned a result only on the acknowledged path. All 3,279 tests,
266 handle and 14 count steps passed. The size suite passed 66/69
primary checks and all six release comparisons. Retain the same
three differences. No Mako run.

**Reference validation of calendar and expression rules**
At `3f57d58059` verified the complete 16,199-history manifest,
58 selections, every required event and seven regenerated indexes.
MongoDB passed 139,680 of 140,512 steps. Of 832 failures, 682
matched the second reading, 52 matched neither and 98 had one
prediction. No steps were lost. Keep the two prepared fsync
timeouts and the source choice after resumption visible. All 3,248
offline tests and 665 of 719 private C programs passed. All 54
public failures have passing release controls. No Mako run.

**Charge a new namespace at the exact message limit**
(`6429d3f768b30e9b`, 16,245 histories, 4,626 rules, 2,209 documents).
Case 11 passed both variants. Verify the BSON sizes, one or two
messages, namespace reindexing and the destination counts. Separate
the cumulative namespace and partial result findings. The same
three failures leave 73/76 primary size checks with all six
release checks matched. All 3,282 tests, 14 count and 266 handle
steps passed. No Mako run.

**First-field order for generated ObjectIds**
(`d9627aff8e35fe4e`, 16,249 histories, 4,628 rules, 2,209 documents).
Check the monitored field sequence and the identity returned
or read back through four C insertion paths. The initial export
rejected a replica implicit session rule on a standalone. Use the
ordinary collection reader there. All 3,284 offline tests, 38
identifier steps and 485 collection bulk steps passed. The size
suite passed 73/76 with the existing three differences and all
six release controls matched. No Mako run.

**Insert validation and write concern details**
(`042ca8dd535f1bff`, 16,251 histories, 4,631 rules, 2,209 documents).
Bind the full server errInfo and require it in the returned item
error. Check the specified concern details, counts and stored row
under a one-shot fault. An early test used a success predicate
excluding the required error arrays. Model command success and
write failure separately. All 3,286 tests, five validation steps,
four concern steps, 38 generated-ID checks and the full 2,462-step
server fault suite passed. No Mako run.

**Command-level time limit on a find explanation**
(`b0f02270a30d3349`, 16,252 histories, 4,633 rules, 2,209 documents).
Check the nested predicate, outer maxTimeMS and empty result
through six generic command entry points. All 3,287 offline tests,
168 explain steps, five insert validation and 38 identifier checks
passed. All six existing public explain.output comparisons still
differ on output pipelines. No Mako run.

**Dotted database and collection arguments**
(`ff2953ce26873dc7`, 16,253 histories, 4,636 rules, 2,209 documents).
The client and database getters both created handles. Each insert
against foo.bar failed before dispatch and left foo's bar.coll
empty. Valid dotted collection controls inserted two rows. All
3,289 tests, nine namespace, 168 explain, five insert validation
and 38 identifier steps passed. Retain the six existing output
explain differences. Four NUL-terminated C name arguments have
no representation for the full input of case 17. No Mako run.

**GridFS names with byte lengths**
(`872ba72cd9701d77`, 16,256 histories, 4,639 rules, 2,209 documents).
Reject an embedded NUL inside a BSON bucketName and preserve the
dotted name in the files lookup. Verify the 120-byte boundary
with ASCII and multibyte UTF-8. All 3,291 offline tests, 21 name,
4,693 GridFS and five insert validation steps passed. Of the 58
separate public GridFS comparisons 15 matched. No Mako run.

**Empty and NUL-containing BSON names**
(`d687b0055e97f888`, 16,288 histories, 4,643 rules, 2,209 documents).
Check 16 read, write and explain command shapes through BSON
and the C simple command interface. Require a published rejection
code, matching C error and unchanged contents of the collection
at the prefix. Include the manual name restrictions in the
authority after the first source check. All 3,293 tests, 224
namespace, 21 name and 168 explain steps passed. Six existing
public output explain checks still differ. No Mako run.

**Catalog and administrative namespace inputs**
(`a595d642b55d4363`, 16,344 histories, 4,649 rules, 2,209 documents).
Cover 44 collection name positions on a standalone, including
catalog and index commands, renames, cleanupOrphaned, mapReduce
and filemd5. Reject empty or NUL-containing names and preserve
the prefix contents. All 3,294 tests, 612 namespace, 21 name
and 4,693 GridFS steps passed. GridFS still matches 15 of 58
independent public checks. No Mako run.

**Routed collection name validation**
(`50b9f3b6902b40b6`, 16,436 histories, 4,651 rules, 2,209 documents).
Exercise 46 placements through mongos, including seven
sharding-specific inputs. Retain independent replies, C errors
and destination checks for each empty and NUL-containing name.
All 3,295 tests, 680 routed steps, 612 standalone namespace
steps and 21 C name steps passed. No Mako run.

**Unacknowledged writes at the document limit**
(`048443881777e2fa`, 16,444 histories, 4,654 rules, 2,209 documents).
Keep retired CRUD case 10 as a libmongoc 2.6.1 check. Count the
generated or supplied identifier bytes and check replacement
documents independently. All 32 new steps, 3,297 offline tests,
14 count and 45 fault steps passed. The size suite passed 105
of 108 steps and all six independent comparisons. The earlier
split and two missing partial results still differ. No Mako run.

**Numbered CRUD requirements and C registrations**
(`efa8eabdc49f1f0f`, 16,444 histories, 4,654 rules, 2,209 documents).
Extract 23 public sections and 14 registered C tests. Require
an executable predicate and a distinct in-section citation for
each link. Keep two removals, the generic explain paths, partial
C name coverage and the delayed invalid replacement visible.
All 3,300 offline tests passed. The 24 ordinary histories plus
replica setup passed 161 steps. The nine fault histories passed
49 steps. Shared cases 5 and 21 use one execution. No Mako run.

**Cursor and command validation before dispatch**
(`8e3538542540efe4`, 16,446 histories, 4,659 rules, 2,209 documents).
Inspect original handle names, five cursor errors before next
and a clean dotted collection. Check ping, insert, drop, watch,
rename and the legacy GridFS getter against the C namespace
tests. Correct a duplicate rule identifier detected by the
extractor. All 3,302 offline tests, 34 name, five validation
and 4,693 GridFS steps passed. The separate GridFS comparison
matched 15 of 58 predictions. No Mako run.

**Reconcile batch limits, partial results and the pool entry counter**
The 58 selections at `7b71156746` covered 16,236 histories and
4,615 rules. MongoDB passed 140,010 of 140,845 steps. All had
verdicts. Three new bulk differences matched a second prediction.
Private libmongoc passed 665 of 719 programs. The pool counter
differed in two of twenty separate repeats. Retain both samples,
the verifier and the unconfirmed published assertion. Rebuild all
seven evidence indexes and verify the full manifest. No Mako run.

**URI namespace diagnostics**
(`8e15104696164362`, 16,456 histories, 4,663 rules, 2,209 documents).
Exercise literal and escaped periods, decoded NUL, constructor
diagnostics and setter recovery in parser-only mode. Reject any
echo of the synthetic source marker. Give the dispatch mock
concrete diagnostic strings. All 3,305 offline tests, 34 name
steps and 49 fault steps passed. All 98 URI settings programs
passed. Private C programs passed 675 of 729 overall, retaining
the 54 existing differences. No Mako run.

**Key vault namespace before enablement**
(`d5904c17c06d8b0f`, 16,461 histories, 4,666 rules, 2,209 documents).
Check a dotted key vault database at explicit construction and at
single and pooled automatic enablement with both bypass settings.
Use the local test provider and verify the absence of application
commands. All 3,308 offline tests, 55 vault name, 1,905 key vault
and 34 namespace steps passed. No Mako run.

**Cached positions across a change-stream batch**
(`28347f464d0e9f36`, 16,463 histories, 4,670 rules, 2,209 documents).
Observe the empty opening batch and one continuation, then
check the event identifier after each buffered read and the
server's post-batch token at the end. Include a later filtered
write. All 3,310 offline tests, 36 position steps and 1,768
stream steps passed. No Mako run.

**Token and operation-time opening positions**
(`63a2dcaa519fba82`, 16,466 histories, 4,673 rules, 2,209 documents).
Bind a live change's token and operation time, close the
cursor and start a new watch with a nonempty first batch.
Check the cached token before iteration and after each event.
Verify the time includes the prior change and each token skips
it. All 3,312 offline tests, 102 position steps and 1,834 stream
steps passed. No Mako run.

**Resume from an acknowledged cursor kill**
(`f86b4a3f01b4757f`, 16,468 histories, 4,678 rules, 2,209 documents).
Match the request ID and server error 43 on the interrupted
continuation. Resume once from startAfter before delivery and
from resumeAfter after delivery. Keep the session, filter and
batch settings, then verify the queued change. All 3,314
offline tests, 144 position, 1,876 stream and 46 cursor reply
steps passed. No Mako run.

**Faults while opening and resuming change streams**
(`8a9e2a32463f53af`, 16,471 histories, 4,682 rules, 2,209 documents).
Pair every attempt with its callback, suppress a failed cursor
cleanup and stop at the first rejected aggregate with retries
disabled. Check the public error document and command counts.
Keep prose controls separate from the 272 linked programs. Add
the private setup to focused replica selections. All 3,317 offline
tests, 56 recovery and four insert fault steps passed. No Mako run.

**Change-stream selection on three members**
(`79621c934552942c`, 16,473 histories, 4,687 rules, 2,209 documents).
Bind the command host and ID to the discovered replica roles.
Interrupt the cursor on its actual owner. Require a primary
or an eligible secondary according to the initial preference.
Match the replacement cursor's continuation and cleanup with
that member. All 3,319 offline tests, 30 member, 144 position
and 56 recovery steps passed. No Mako run.

**Change stream batches through mongos**
(`1d04ae8a93ab0aa3`, 16,479 histories, 4,693 rules, 2,209 documents).
Pair every clean empty continuation with its cached token and
the next command. Require delivery within the bounded watch.
Check buffered and split events, lost tokens and recovery after
a cursor kill. All 3,321 offline tests, 106 routed steps, 1,974
stream steps, 30 member steps and 56 recovery steps passed.
No Mako run.

**Change stream failures through a router**
(`971b2ad2d266d938`, 16,482 histories, 4,699 rules, 2,209 documents).
Use one endpoint of an isolated router pair to test opening,
resume and cleanup failures. Check nearest on each aggregate,
and require no stream error after a failed cleanup followed by
a successful empty continuation. All 3,322 offline tests, 50
routed stream, 56 replica recovery and 998 router fault steps
passed. No Mako run.

**Collection names and routed commands audit**
At `098fe121ee` all 58 selections covered 16,436 histories and
4,651 rules. Of 142,249 MongoDB steps, 141,414 passed. All
steps received a verdict. There were 835 differences and 54
private program failures. Independently checked the full command
index, six report tables and the assertion index. Preserve the
router counter mismatch and twenty passing repeats on fresh
pairs. No Mako run.

**Numbered change stream tests**
(`5455b1caa14cead5`, 16,482 histories, 4,699 rules, 2,209 documents).
Trace all 19 numbered entries in the change stream test plan.
Six were removed upstream. Require rule sites for all 25 applicable
replica and router combinations across 13 active entries, including
the case without a numbered C test. All 3,325 offline tests and 304
stream, 56 replica recovery, 50 router recovery and 161 CRUD prose
steps passed. No Mako run.

**Retryable writes through one or two routers**
(`97d1956e2dadc1d9`, 16,486 histories, 4,705 rules, 2,209 documents).
Identify each mongos by its own control connection and require
paired C events on the observed ports. Test both possible first
routers, a single-seed disconnect and a single-seed labeled error.
Check cleanup separately on each router. All 3,328 offline tests,
48 focused retry steps, 1,024 router fault and 56 replica recovery
steps passed. Endpoint observations alone cannot prove why the
driver chose the alternate router. No Mako run.

**Retryable reads through one or two routers**
(`9a5896abdc9512fd`, 16,488 histories, 4,707 rules, 2,210 documents).
Pin the retryable read prose plan. Require paired find failure events
on different mongos ports for two seeds. For one seed, require a
successful retry on the same port and the seeded document in the
first batch and C cursor. No read attempt may have a transaction
number. All 3,329 offline tests, 63 retry steps, 1,039 router fault
steps and 50 stream router recovery steps passed. No Mako run.

**Retry error selection and adaptive attempts**
(`5a45391b4e011bf1`, 16,495 histories, 4,716 rules, 2,210 documents).
Change failCommand from a separate control connection during
the first callback. Cover the first, last and last possibly
executed write, and the shared overload retry limit for reads
and writes. Extend independent comparisons to bounded native
calls with separately checked cleanup and readback. All 3,333
offline tests and 63 router steps passed. Of 61 retry steps,
60 passed. The same discrepancy occurred in the full control
suite (2,526/2,527). With no errmsg in the write concern
document the C error code was zero instead of 91. The release
predicate matched, as did the separate case with a message.
No Mako run.

**Write concern errors across C interfaces**
(`bd87461f1dbbd592`, 16,498 histories, 4,720 rules, 2,210 documents).
Check the find-and-modify, command helper and client bulk variants
of write prose test 3. The command helper issued one unnumbered
insert despite the second armed error. The bulk exception retained
the original reply but lacked the result and concern entry required
by the public specification. That and the earlier message-less
discrepancy matched separate C source predictions. All 3,335 offline
tests and 63 router steps passed. The controls passed 2,540 of
2,542 steps including 74 of 76 focused retry steps. No Mako run.

**Read retry selection on a voting replica set**
(`354e7c6777882b5e`, 16,502 histories, 4,725 rules, 2,210 documents).
Record paired hosts and server IDs on all four combinations of
overload and retargeting. Use primaryPreferred with a causal session
and the seed operation time. Only an overload with retargeting enabled
moved to a secondary. All 3,337 offline tests, 40 member steps and
63 router steps passed. The same two write discrepancies matched
the C source predictions (74/76 focused, 2,580/2,582 control steps).
No Mako run.

**Cursor recovery and namespace audit**
MongoDB passed 141,653 of 142,489 steps on `69d06f9ee4`, with no
skipped steps. A pool count left one of 6,303 modeled assertion sites
unconfirmed. All 158 active command names have required C event evidence.
The private C suites passed 675 of 729 programs. No Mako run.

**Two borrowers on one pooled C client**
(`d62b78a460b89423`, 16,504 histories, 4,728 rules, 2,210 documents).
Queue reads and inserts behind a held client. Compare both results,
command attempts and final contents. libmongoc does not expose the
CMAP checkout failures. All 3,339 offline tests, 52 focused pool
steps, 413 discovery steps and 40 replica member steps passed.
Two of 76 sequence steps still differ, both matching the independent C
predictions. No Mako run.

**Measured C driver retry paths**
At `58e6cd54d8`, instrument the pinned C driver twice in private builds.
Both 20-program runs took the expected branches on 24 reselections.
Each matched 177 of 179 public checks and both independent predictions.
The verifier rejected 120 changed counters per archive. No Mako run.

**Connection pool event order during a retry**
(`4901ca2b97bda4e5`, 16,506 histories, 4,730 rules, 2,210 documents).
Observe checkout, pool clear and connection checkout failure with
two concurrent callers using the pinned Rust driver's CMAP API.
All 3,342 offline checks, 54 focused event steps, 823 driver helper
steps and 52 separate C pool steps passed. No Mako run.

**Numbered retry scenarios**
(`1e36994808da3eed`, 16,506 histories, 4,730 rules, 2,210 documents).
Extract eight read and ten write scenarios and 20 C registrations.
Link the 17 applicable cases to 24 distinct programs and preserve
the removed storage engine prerequisite. All 3,345 offline tests
passed. Five focused suites passed 283 of 285 steps. Both differences
matched the independent source predictions. No Mako run.

**C driver storage engine error handling**
(`2da52b4821712e76`, 16,511 histories, 4,732 rules, 2,210 documents).
Check code, prefix, case sensitivity and message offset with five
private inputs. Compare the server error and reply, transaction number
and explicit session on the wire. All 3,347 offline tests passed.
The private C selections passed 680 of 734 programs including all nine
write-error cases. The live checks passed 180 of 182 steps with both
independent comparisons satisfied. The removed engine remains unavailable
in 8.0. No Mako run.

**Numbered client backpressure tests**
(`56728d67f88d8311`, 16,515 histories, 4,736 rules, 2,210 documents).
Bind generated identifiers over repeated insert attempts. Verify the
default, one and zero adaptive retries through command events, server
entry counts and cursor labels. Mark the removed and MongoDB 9.0
cases separately. All 3,349 offline tests and 47 adaptive checks
passed. The two separate retry discrepancies reproduced in the 76-step
selection and the 2,603-step control suite. Both independent source
predictions matched in each. No Mako run.

**Backoff timing with fixed jitter**
On `2d6370acd0`, run ten pairs with zero and unit jitter using the
C test hook. All 320 steps passed. The added time ranged from
599,794 to 600,473 microseconds. Recheck the strict thresholds and
reject 60 altered measurements. No Mako run.

**Driver specifications source inventory**
(`29736bdeb2b8bb72`, 16,515 histories, 4,736 rules, 2,324 documents).
Audit all 163 Markdown, reStructuredText and text files in the
pinned driver source tree. Identify 54 redirects, the deprecated
bulk specification, 32 prose test sections and 3,611 candidate lines
with modal terms. Preserve direct citations as a navigation aid.
All 3,353 offline tests passed. Four focused selections passed 213 of
215 steps with both separate C predictions satisfied. No Mako run.

**Numbered change stream scenario audit**
Reconcile all 58 selections at `5b6dcba277`. MongoDB passed 141,832
of 142,667 steps and the private C driver passed 675 of 729 programs.
Of the 6,303 modeled assertion sites, 6,294 matched and nine differed.
No scheduled step or modeled assertion lacked a verdict. No Mako run.

**Session pool order on direct and borrowed clients**
(`a5d81eb01386e600`, 16,519 histories, 4,739 rules, 2,324 documents).
Run session prose 2 literally and after a ping on each session.
All 3,355 offline tests passed. Of 70 focused steps, 66 passed.
Four unused identifiers differed, all matching the C pruning rule.
Check each later call through destruction. All 522 primary checks
in sessions, pool settings and session options passed. Four separate
public comparisons still differ in sessions. No Mako run.

**Return implicit sessions with buffered rows**
(`681b29ace9b17ac9`, 16,521 histories, 4,742 rules, 2,324 documents).
Observe the implicit session during a live cursor and after the last
server batch, with one row still buffered in both final-batch cases.
All 3,356 offline tests and 77 session buffer checks passed. The
cursor and snapshot suites passed 749 steps. Four of 70 reuse steps
still differ, with all four matching C pruning. No Mako run.

**Cursor session continuity for five read preferences**
(`55f5b746e44cbcfc`, 16,536 histories, 4,744 rules, 2,324 documents).
Use a standalone, a single direct replica connection and a
discovered three-voter set for session prose 11. Check the
selected role, server ID, host, UUID and open cursor ID together.
All 3,358 offline tests passed. All 477 preference, 77 buffer and
552 cursor steps passed. Four of 70 reuse checks still differed
and all four matched the C source prediction. No Mako run.

**Cursor session continuity through mongos and a load balancer**
(`5034a77647ecb5d8`, 16,547 histories, 4,746 rules, 2,324 documents).
Extend session prose 11 to ten routed combinations with a private
three-voter config shard. Match the service ObjectId and server
connection ID on load-balanced continuations. All 3,360 offline
tests and 324 routed checks passed. All 477 preference, 313 voter
and 77 buffer steps passed. Six independent voter comparisons
still differ. No Mako run.

**Forward the exact received cluster clock**
(`897bb7ae1cc5cfd9`, 16,555 histories, 4,747 rules, 2,324 documents).
Test session prose 3 for ping, aggregate, find and insertOne using
a new client per pair on a replica member and mongos. Compare the
whole signed clock, including its binary hash and key ID. All 3,362
offline tests passed. The clock, causal, routed and direct preference
selections passed 28, 469, 324 and 477 steps. No Mako run.

**Observe heartbeat clocks after an independent write**
(`3fbe7e653581dac5`, 16,557 histories, 4,752 rules, 2,324 documents).
Run session prose 20 with a single client and a pool. Require a
complete post-write monitoring exchange and compare the original
application clock on the next ping. All 3,365 offline tests and
540 focused steps passed. The fresh pool's first ping conflicts
with one separate public prediction from session test 3. No Mako run.

**Session pool ownership across a real fork**
(`c76db21c48b16fc7`, 16,561 histories, 4,756 rules, 2,324 documents).
Fork isolated single-threaded clients with an outstanding or a
returned session. Require child reset and a new UUID without a
command. All 3,367 offline tests passed. Of 36 fork steps, 34
passed. Two parent UUIDs differed on unused sessions. The C
pruning comparison matched both and all four differences among
70 reuse steps. Lifetime and heartbeat suites passed 78 steps,
with one independent clock dispute. No Mako run.

**Session arguments on ten collection helpers**
(`dd4b5194e5e0d3b8`, 16,571 histories, 4,759 rules, 2,324 documents).
Bind the session option before destroying a handle. Require local
rejection by another client and after disposal. Compare explicit
and implicit UUIDs and read the resulting data. All 3,369 offline
tests and 112 new checks passed. Sessions and session options passed
333 steps with four independent disagreements. Two of 36 fork steps
differed, both matching C pruning. No Mako run.

**Session ownership on generic command helpers**
(`41b9e1c82ca48adc`, 16,586 histories, 4,760 rules, 2,324 documents).
Issue generic commands through client, database and collection
handles with raw read and write commands and dedicated read,
write and read-write entry points. Check both output collections.
All 3,371 offline tests and 175 command checks passed, along
with 112 collection, 894 driver settings and 62 client lifetime
steps. No Mako run.

**Session ownership on catalog enumeration and index methods**
(`b17428aeb10cddc3`, 16,593 histories, 4,761 rules, 2,324 documents).
Add seven session pairs for filtered collection and database
listings, index creation, removal and enumeration. All 3,372
offline tests and 86 new steps passed. The 112 collection and
175 generic command steps passed. The catalog suite passed
2,809 of 2,819 steps, retaining ten modified-count differences
on path updates. Twelve of 28 independent predictions matched.
No Mako run.

**Session ownership on namespace changes and delayed reply evidence**
(`a8a3fb4c1842c0b0`, 16,597 histories, 4,763 rules, 2,324 documents).
Check the session on creation, deletion and renaming of private
collections and deletion of two disposable databases. Verify names
and the renamed handles. Attribute delayed ping timing to the reply
after the overlap check. Keep both short waits as failures.
All 3,374 offline tests and all 429 namespace, catalog, collection
and generic command steps passed. No Mako run.

**Full retry audit** (`2d6370acd0`, digest `56728d67f88d8311`).
All 58 selections and all 16,515 histories were reconciled. All
3,349 offline tests passed. MongoDB passed 142,061 of 142,899
steps, with no unchecked tail. Of 838 differences, 687 matched
a second prediction. Two retryable write comparisons, two short
delays and two expired fsync waits remain visible. The private
C driver passed 680 of 734 programs. Independently regenerated
the seven indexes. No Mako run.

**Session options on findAndModify**
(`0738126a7380288c`, 16,600 histories, 4,764 rules, 2,324 documents).
Exercise update, replacement and deletion with the session
appended to the find-and-modify options. Check returned images,
local rejection by another client and after disposal, and final
data. All 3,375 offline tests and all 466 session checks passed.
No Mako run.

**Session options on GridFS file lookups**
(`030aae12641ec01e`, 16,602 histories, 4,766 rules, 2,324 documents).
Open one private GridFS prefix on two clients. Check the selected
file id, list error and single-file limit with and without the
session option. Reject unregistered identifiers without sending a
command. All 3,376 offline tests and 34 new checks passed, along
with 537 file, 357 retry, 112 collection and 175 generic command
steps. No Mako run.

**Session lifetimes on all three watch scopes**
(`bf70bfd9d13c9c14`, 16,605 histories, 4,768 rules, 2,324 documents).
Carry the same explicit or implicit session from the opening
aggregate through getMore and killCursors. Read creation errors
from the returned handle before and after trying to advance it.
All 3,378 offline tests and 97 new checks passed, along with
1,974 stream, 695 watch, 34 GridFS and 86 catalog steps.
No Mako run.

**Session options and setter order on collection bulks**
(`27f936e9d65dc2a3`, 16,608 histories, 4,770 rules, 2,324 documents).
Check all three groups on a mixed ordered bulk. Exercise the
constructor and both client and session setter orders, using live
same-client pointers. Observe local errors through append and
execution on foreign and expired options. All 3,380 offline
tests and 875 bulk, watch, GridFS and collection steps passed.
Both published collection bulk examples matched. No Mako run.

**Implicit sessions at concurrent checkout**
(`162979bb28255bf5`, 16,609 histories, 4,771 rules, 2,324 documents).
Start eight C workers together five times on a one-client
pool with retryWrites enabled. Validate all 40 results and
count distinct UUIDs from the actual command-started events.
All 3,383 offline tests and 10 checkout, 189 pool settings,
147 bulk and 97 watch checks passed. Four of 70 reuse steps
differed, all matching C pruning of unused IDs. No Mako run.

**Session support at connection and at first use**
(`bf4cb36caf61e755`, 16,612 histories, 4,775 rules, 2,324 documents).
Check the unchanged handshake and two controlled replies with
missing and null session timeouts. All 3,385 offline tests passed.
MongoDB passed 20 of 22 support checks. Both startup failures
matched C and blocked use of an explicit handle. The 10 checkout,
16 heartbeat, 164 session and 169 option steps passed with five
independent public differences. No Mako run.

**End-of-test session ownership**
(`3a29e1eb68360d52`, 16,612 histories, 4,776 rules, 2,324 documents).
Compare the two used UUIDs from each of 47 healthy method
histories with the complete endSessions list at client destruction.
All 3,387 offline tests and 763 cleanup, 62 lifetime and 10 checkout
checks passed. Of 22 support checks the two immediate creation
errors differed from the public rule and matched C. No Mako run.

**Numbered driver session tests**
(`14f8133467dcfe12`, 16,615 histories, 4,779 rules, 2,324 documents).
Mapped 23 entries, 33 C helper registrations and 237 rule links.
Eighteen entries have executable cases, with all five exclusions
accounted for in the index. All 3,390 offline tests passed. The
MongoDB session-prose selection passed 1,806 of 1,814 checks.
Six unused UUID differences and two creation errors matched C
predictions. The first pooled ping omitted the clock as C predicted.
The public prediction differed. All 192 option and 763 cleanup checks
passed. The separate support run repeated both creation errors.
No Mako run.

**Full session audit at `3c90d0cda3`**
Verified all seven derived indexes against the immutable sources and
reconstructed command evidence across 58 selections. MongoDB passed
143,044 of 143,887 steps. Of the 843 failures, 693 matched a second
source, 52 matched neither and 98 had one prediction. The private C
driver passed 680 of 734 programs. Corrected the source attribution
of the first pooled ping in the focused session report above.
No Mako run.

**Transaction router selection after commit**
(`50ef99ffa9fb68f9`, 16,617 histories, 4,783 rules, 2,324 documents).
Check 50 fresh transactions and 50 plain reads on the original
session after commit. Both samples used both discovered routers.
Each in-transaction commit retained the statement's address and
server id. All 3,393 offline tests, 486 sample checks, 46 two-router
checks, 877 pinning checks and ten checkout checks passed.
No Mako run.

**Collection write concern inside a transaction**
(`238025c4eb7da0c4`, 16,619 histories, 4,784 rules, 2,324 documents).
Read back the unacknowledged collection setting. Check that the
statement omits writeConcern, returns one generated ObjectId and
stores it after commit under default and majority transaction
options. All 3,395 offline tests, 20 default checks, 486 selection
checks, 192 session option checks and 1,189 primary transaction
checks passed. Two of twelve separate published predictions matched
in the transaction suite. No Mako run.

**Pool-cleared transaction labels**
(`8771c501f0d328c9`, 16,621 histories, 4,786 rules, 2,324 documents).
In the public Rust observer, use the first find start to release
an explicit session waiting behind a one-connection pool. Observe
the second checkout before the clear, one failed command, the
specific checkout error and the presence of TransientTransactionError
only inside a transaction. All 3,398 offline tests, 54 transaction
pool checks, 54 retry pool checks and 877 helper checks passed.
No Mako run.

**Application results from transaction callbacks**
(`fa2eb2b64b5b93e6`, 16,623 histories, 4,788 rules, 2,324 documents).
Verify the C application's exact error code and message. In the
pinned PyMongo observer check a returned document, the identity
of a thrown exception, the caller's session, both terminal
commands and persisted rows. All 3,400 offline tests, 121 C
callback checks, ten helper checks and 1,189 primary transaction
checks passed. Two of twelve separate transaction predictions
matched. No Mako run.

**Convenient transaction backoff**
(`3a40ec3de4c30ead`, 16,624 histories, 4,789 rules, 2,324 documents).
Compare two public with_transaction calls on separate sessions
with the release test's fixed jitter hook. Check the two 13-entry
commit faults separately, every attempt, the duration difference
and exactly two surviving generated ids. Keep the 272 published
programs separate from additional prose programs in the coverage
test. All 3,403 offline tests and all 41 paired, 47 adaptive,
121 callback and 206 commit checks passed. No Mako run.

**Convenient transaction retry deadlines**
(`1becebf27a6dac3c`, 16,627 histories, 4,792 rules, 2,324 documents).
Use the pinned session header and the driver's test setting for
a 10 ms deadline. Real server delays expire one callback and both
commit retry branches. Require the exact previous errors and labels.
All 3,405 offline tests, 59 timeout checks, 41 backoff checks and
121 callback checks passed. Two of 76 retry sequence checks differed
and matched the independent C release predictions. No Mako run.

**Public transaction timing measurements at `47209791d7`**
The default 120-second limit allowed a second callback at 118 seconds.
After 121 seconds all three error paths stopped at one invocation.
Labels survived unchanged. The five additional paired delays ranged
from 2.288 to 2.299 seconds. All 328 checks including initialization
passed, and the verifier rejected seven altered records. See the
[measurements](validation/README.md#public-transaction-deadline-and-measured-backoff)
for the exact values and replay instructions. No Mako run.

**Transaction prose source trace**
(`9ce15ab9093cf211`, 16,627 histories, 4,792 rules, 2,324 documents).
Link all ten transaction scenarios to 14 histories across libmongoc,
the Rust observer and PyMongo. Check the callback return contract
and C test registrations. All 3,407 offline tests and 791 checks
across the seven MongoDB selections passed. No Mako run.

**GridFS abort and original file identity**
(`a7e8f29e1aa64af9`, 16,628 histories, 4,793 rules, 2,324 documents).
The GridFS prose case observes two second-file chunks, aborts the
upload and checks both downloads and collections. All 3,409 offline
tests passed. MongoDB matched 23 new steps and 550 existing abort
steps, 4,716 GridFS steps, 48 file ID steps and 130 copy steps in
overlapping selections. Independent public checks matched 5 of 22
in grid-abort and 15 of 58 in gridfs. No Mako run.

**Full session method audit** at `b9506ce05b` (contract
`14f8133467dcfe12`). Reconciled all 58 selections. All 3,390
offline tests passed. MongoDB matched 143,847 of 144,693 checks.
Every scheduled step has a verdict. The private C suites matched
680 of 734 programs. Two immediate session errors matched the
separate C prediction. A second router's commit counter differed.
Both ten-second fsync waits expired on an isolated replay as well.
Verified the reports and command evidence. No Mako run.

**BSON vector storage and comparison**
(`64f601493b4bec0a`, 16,630 histories, 4,795 rules, 2,324 documents).
Extract all 23 libbson fixtures and verify the 21 numeric and 16
binary inputs independently. MongoDB stored and returned the 16
canonical binaries and four controls. Compare exact subtype and
payload, both sort directions and every distinct value. All 3,412
offline tests and 46 raw and C command steps passed. No Mako run.

**Typed libbson vector interfaces**
(`e57da4f3c5301bcd`, 16,656 histories, 4,799 rules, 2,324 documents).
Test 11 separate C functions including one inline packed writer.
Compare canonical bytes, view types, rounded element values, input
errors, unmodified destinations and ignored bits. All 3,416 offline
tests, 94 local calls across 26 programs and 46 MongoDB vector
storage checks passed. The C array API takes no explicit padding.
No Mako run.

**Vector metadata and comparison in PyMongo**
(`8c204b2bb636edef`, 16,657 histories, 4,800 rules, 2,324 documents).
Combine the public array constructor with a live replica-set write
and sorted read. Check all 23 numeric and 18 binary inputs, including
the two one-bit prose examples. The pinned observer rejects nonzero
ignored bits on encode, warns on decode and compares exact values.
All 3,419 offline tests, five focused steps, 46 storage checks and
892 driver-helper steps passed across overlapping selections.
No Mako run.

**BSON corpus prose**
(`52d63a84521334cc`, 16,665 histories, 4,805 rules, 2,324 documents).
Cover both numbered sections. Preserve duplicate fields in raw
bytes, iterator order, reconstruction and Extended JSON. Distinguish
first-value lookup from duplicate validation. Reject embedded nulls
in root and nested keys and both regex components. All 3,423 offline
tests, 29 local calls and 46 storage checks passed. No Mako run.

**BSON corpus conversions**
(`a37e9a62009406ae`, 18,813 histories, 4,812 rules, 2,324 documents).
Extract 995 cases across 34 files and keep every release exclusion.
Of 2,148 local programs, 2,143 matched. Two JavaScript conversions
with embedded nulls, two quoted double formats and a numeric date
parse differed. All five have published C exclusions. All 3,428
offline tests and 46 MongoDB vector checks passed. Reproduced the
earlier 734-program private report byte for byte. No Mako run.

**BSON storage and column validation**
(`5c71b0e2211ba7da`, 18,877 histories, 4,816 rules, 2,327 documents).
Check all 737 valid BSON corpus examples as embedded documents
through both OP_MSG and libmongoc. MongoDB preserved 736 payloads
byte for byte. It rejected the non-column subtype 7 sample with
code 378 and accepted a valid column under the same id. All 3,432
offline tests, 132 storage and 46 vector steps passed. No Mako run.

**Full transaction and GridFS audit** at `d5a4cd660b`.
All 3,409 offline tests passed. MongoDB matched 144,476 of
145,320 steps with 844 differences. Of those, 695 matched a
second prediction. All new histories passed. The private C suites
passed 680 of 734 programs. Verified the 58 selections, command
evidence and published indexes. No Mako run.

**Command log lengths**
(`59c33e8ce915ec2d`, 18,881 histories, 4,820 rules, 2,327 documents).
Exercise the three command logging prose tests. Verify the default
and explicit limits, both sides of a successful Unicode read and
each of the 113 published error-command prefixes. Account for the
114 unknown-command controls separately. All 3,437 offline tests,
3,176 log-limit and 145 prior command-log steps passed. No Mako run.

**Public pool options and setup errors**
(`2bac573a15c37379`, 18,884 histories, 4,823 rules, 2,327 documents).
Cover all five CMAP prose checks with PyMongo. Verify client and
pool settings on all three voting members by URI and arguments,
plus the connectionError event on a failed application handshake.
All 3,439 offline tests, 79 pool and 3,176 log-limit steps passed.
Keep C event support separate. No Mako run.

**URI diagnostics and representation**
(`4451736397e3eb71`, 18,898 histories, 4,827 rules, 2,327 documents).
Exercise 14 local C programs and compare exact diagnostics on
canonical mechanisms, parsed integers and malformed inputs. Check
the documented raw getter without serializing its return value.
The method name omits the disclosure warning. All 3,442 offline
tests, 32 local calls and 3,176 MongoDB log steps passed. No Mako run.

**URI disclosure examples**
(`e2169b4d7ad1c9a9`, 19,022 histories, 4,829 rules, 2,327 documents).
Extract 102 public sentinel and 22 C input exclusions. All 496
local calls passed. Both URI constructors accepted 34 inputs and
rejected 90. Check the client's warning wrapper on rejection only.
All 3,445 offline tests and 145 MongoDB command-log steps passed.
No Mako run.

**Typed URI diagnostics**
(`ed81eac60a82fcd2`, 19,047 histories, 4,832 rules, 2,327 documents).
Extract 23 typed and position fixtures. Check every warning and
error, query-relative code point offsets, the missing equals sign
and preservation of a mixed-case mechanism on success. All 3,447
offline tests, 49 local calls and 3,176 MongoDB log steps passed.
No Mako run.

**DNS TXT defaults and trace diagnostics**
(`09d9100706ce2669`, 19,062 histories, 4,835 rules, 2,327 documents).
Check URI precedence and TXT diagnostics on 17 records. The
15 programs passed all 50 calls. A separate tracing build passed
all 546 calls in 139 URI and TXT programs, including 90 client
rejections. All 3,451 offline tests and all 145 MongoDB command
logging steps passed. No Mako run.

**SRV validation and copying**
(`6864d4c80c6d27d6`, 19,096 histories, 4,839 rules, 2,327 documents).
Check 81 SRV target decisions including all 55 assertions from the
C release tables. Validate short service names, internationalized
suffixes, reserved single labels and copying before resolution.
All 3,454 offline tests, 173 local calls and 145 MongoDB command
logging steps passed. No Mako run.

**Optional public suffix algorithm**
(`74da4e7b44b6431b`, 19,109 histories, 4,840 rules, 2,328 documents).
Evaluate 13 published suffix examples against the 10,334-rule
list, including exceptions and internationalized names. Check
the separate C label-count behavior on the same inputs. All
3,457 offline tests, 33 local calls and 145 MongoDB command
logging steps passed. No Mako run.

**Full BSON corpus and storage audit** at `7d2ad5d45b`.
All 145,503 MongoDB steps received a verdict. Of the 846
differences, 695 matched another prediction, 52 matched neither
and 99 had no second prediction. All storage checks passed.
The private C suites passed 2,857 of 2,916 programs. Five
corpus differences are also C release exclusions. Verified all
seven reports and reconstructed command evidence. No Mako run.

**Initial SRV and TXT discovery**
(`b06b74196c7fe6bf`, 19,178 histories, 4,844 rules, 2,328 documents).
Join the release's 64 cases to the public DNS zone. Check the
two conflicting custom-service inputs separately. The 65 seed
programs passed all 133 calls. Of four additional ordering checks,
the driver rejected two URI-only conflicts before both required
lookups. All 3,462 offline tests and 145 MongoDB command logging
steps passed. No Mako run.

**SRV polling against mock changes**
(`1ed13d0e3e09d624`, 19,195 histories, 4,849 rules, 2,328 documents).
Exercise polling cases 1–13, retained identities, random subsets,
heartbeat recovery, TTL limits and the initial SRV topology with
and without directConnection. All 3,466 offline tests, 58 calls
in 17 driver programs and 145 MongoDB command logging steps
passed. The two validator cases remain outside the C surface.
No Mako run.

**Public DNS deployment cases**
(`008a7b6a645d7dcd`, 19,262 histories, 4,850 rules, 2,394 documents).
Pin 66 public deployment fixtures separately from the C release.
The 67 construction histories include both custom-service inputs
and preserve the later topology and ping requirements. All 3,469
offline tests, 143 mock calls and 145 MongoDB command logging
steps passed. No Mako run.

**Live initial DNS discovery** at contract `008a7b6a645d7dcd`,
harness `16685d54425f2976`. Run the staged container with only
loopback networking. Across 528 client instances the pinned C
driver passed all 232 rejections, 296 initial checks, 240 pings
and 248 final rosters. Verify access control on each member and
router. All 3,473 offline tests, 143 local calls, 45 MongoDB
balanced endpoint steps and 145 command log steps passed.
No Mako run.

**Full URI diagnostics and logging audit** at `8eb51f6c72`
(19,062 histories, 4,835 rules, 65 selections). The 3,451 offline
tests passed. MongoDB passed 147,838 of 148,682 steps. Of 844
differences, 695 matched a second predicate. Private C programs
passed 3,035 of 3,094. Verified all seven generated reports against
the [saved audit](validation/README.md#uri-diagnostics-and-command-logging).
No Mako run.

**C handshake environment**
(`8f073d53cbfd894a`, 19,276 histories, 4,856 rules, 2,394 documents).
All 3,478 offline tests passed. The 14 MongoDB handshakes include
all nine published cloud and container examples. Thirteen matched
the public rules. The FUNCTION_NAME case matched the separate
C release condition. All 93 compression checks passed. No Mako run.

**Agent metadata in the first handshake**
(`e1f92b30c6c5758e`, 19,306 histories, 4,859 rules, 2,394 documents).
All 3,481 offline tests passed. Extract and check all fourteen
published inputs and all twelve named variables in precedence order.
MongoDB received the expected omissions in all three negative cases.
For 27 populated cases the C release omitted the agent, matching
the separate release check each time. No Mako run.

**Independent handshake observer**
(`0d94e72a372f02ed`, 19,350 histories, 4,862 rules, 2,394 documents).
All 3,484 offline tests passed. The isolated PyMongo observer met
the public predicates in 43 of 44 MongoDB programs. The combined
AWS and Vercel case omitted the required Vercel identification.
Each program checks the initial handshakes on both connections and
a successful explicit hello. No Mako run.

**Arbitrary authentication names in handshake replies**
(`b479f6a91badd975`, 19,356 histories, 4,863 rules, 2,394 documents).
All 3,486 offline tests passed. Six private C programs passed all
48 calls with unknown, mixed, recognized and empty lists. Each
connection completed its ping. The live handshake observer repeated
43 of 44 public matches with the same Vercel difference. No Mako run.

**Metadata updates on fresh connections**
(`678576b548eefa83`, 19,396 histories, 4,870 rules, 2,394 documents).
All 3,491 offline tests and 40 MongoDB metadata programs passed.
The eleven numbered tests include two struck-out cases retained
as extra controls. The isolated handshake observer again matched
43 of 44 public cases. No Mako run.

**PLAIN options before connecting**
(`0a98e3d713ac5569`, 19,398 histories, 4,871 rules, 2,394 documents).
All 3,493 offline tests and both MongoDB programs passed.
Each invalid input produced the prescribed diagnostic with no
connection. Separate controls accepted the ordinary options and
completed a credential-free ping. No Mako run.

**Router selection under load**
(`5aad1623f073e93f`, 19,399 histories, 4,872 rules, 2,394 documents).
All 3,497 offline tests and 23 two-router steps passed. After ten
connections on each router were ready, the delayed router received
14 of 100 finds. Its delay counter increased by fourteen. With the
control removed the split was 489 and 511. Both PLAIN option tests
passed again. No Mako run.

**Streaming heartbeat timing and callback order**
(`21f5cc6c5c5f977e`, 19,403 histories, 4,875 rules, 2,394 documents).
All 3,501 offline tests and 52 monitoring steps passed. The
standalone, replica and router samples show awaited intervals
between 500 and 501 ms. Each delayed server estimate crossed
250 ms within five seconds. The private heartbeat event prefix
and all 23 two-router selection steps passed. No Mako run.

**Operation timeout across batches**
(`82cd93c62c47674a`, 19,405 histories, 4,877 rules, 2,394 documents).
All 3,505 offline tests and both live deadline programs passed.
Command budgets decreased from 1,995 to 745 ms on insert and
1,996 to 550 ms on bulkWrite. The bulk exception exposed a
nested timeout and two confirmed inserts with its own timeout
flag false. Both delay counters increased by two. No Mako run.

**Authenticated handshake deadlines**
(`fcf4ec47be10553f`, 19,409 histories, 4,880 rules, 2,394 documents).
All 3,508 offline tests passed. In the four new private TLS cases the
background refresh reached readiness. The ten millisecond pool case recorded
creation without the required close. Both fresh inserts timed out in
19.500–20.464 ms, beyond the 15 ms ceiling. All controls fired and were
removed. Preserve the three differences and compare only event names,
durations and counts without persisting account data. No Mako run.

**Unavailable seed deadlines**
(`625f71be3aef202e`, 19,413 histories, 4,881 rules, 2,394 documents).
The 3,511 offline tests passed. All four unavailable seed URIs
produced the expected selection error without sending a ping.
Each exceeded 15 ms (500.415–500.846 ms). The separate private pings
passed. The metadata cases passed 40/40, batch checks 2/2 and
handshake environment cases 43/44. The mixed provider case still
missed Vercel. No Mako run.

**Full DNS audit** at `4d3c8b7c04` (contract `008a7b6a645d7dcd`,
19,262 histories, 4,850 rules). The 71 selections account for all
148,682 MongoDB steps. Of 846 differences, 695 matched another
prediction, 52 matched neither and 99 had one prediction. All 528
additional DNS deployment runs passed. Private C passed 3,233 of
3,294 programs. Two differences occurred before DNS resolution.
Regenerated all seven indexes against the frozen audit. No Mako run.

**Session deadlines and abort suppression**
(`53996838170f65f2`, 19,419 histories, 4,884 rules, 2,394 documents).
All 3,515 offline tests passed. The two topologies passed 144 of
150 steps including their independent setup. Four endSession
calls returned normally after a delayed abort failed. This matched
the separate transactions prediction in every case and missed
the published timeout prediction. Both callback transactions retried
the insert and succeeded. The Python session has no independent
defaultTimeoutMS setter. Keep that variant open. No Mako run.

**GridFS stream failures**
(`818dd70f7e0b27ce`, 19,428 histories, 4,887 rules, 2,394 documents).
All 3,518 offline tests passed. Each of three MongoDB deployments
passed the close, abort and read checks including the exact read
namespace sequence. All 153 steps including setup passed. The
stream durations were 154.116–177.516 ms. A timeout at final
operation does not establish a shared stream lifetime. No Mako run.

**GridFS lifetime across caller delays**
(`ad090f49744e42cc`, 19,431 histories, 4,888 rules, 2,394 documents).
All 3,519 offline tests passed. All nine server-delay checks and
their setup steps passed again. In each additional standalone case
the driver sent file commands after 225 ms of caller idle time and
completed successfully despite a 150 ms limit. Preserve the three
differences, with 153 of 156 steps passing overall. No Mako run.

**Handshake and server monitoring audit** at `3707dd9325`
(`21f5cc6c5c5f977e`, 19,403 histories, 4,875 rules).
All 3,501 offline checks passed. The [72 selections](validation/README.md#handshake-and-server-monitoring)
account for 148,887 MongoDB steps and 3,300 private C programs.
Retain the first replica timeout and the complete sync-chaining retry.
In the reconciled audit MongoDB matched 148,013 steps. Of 874 differences,
723 matched another source, 52 missed both and 99 had one prediction.
One pool recovery counter remains unconfirmed. The private C driver
passed 3,239 programs. No Mako run.

**Session, cursor and key vault deadlines**
(`3711b6afe0caab0a`, 19,465 histories, 4,897 rules, 2,394 documents).
All 3,530 offline checks passed. The [timeout inventory](inventory/timeout_prose.jsonl)
maps 47 histories to ten numbered sections. The mongocryptd check
remains gated. Four selections passed 785 of 808 MongoDB steps
including setup. The three ordinary tailable finds matched the
separate server rejection check. All capped iterations passed.
Two blocking change streams issued one getMore and four invalid
await settings were accepted. The recovery tests passed.
Python suppressed four abort errors and retried two callbacks to
success. Node.js returned six endSession timeouts after 152–154 ms,
past the 150 ms limit. Both Node.js callback timeouts passed.
Seven of nine vault operations met every check. On standalone, one
expired before the find and one during setup. Neither demonstrated
the intended server delay. No Mako run.

**Local encryption examples and faster source export**
(`64d6158aa540734f`, 19,485 histories, 4,924 rules, 2,394 documents).
The [numbered inventory](inventory/encryption_prose.jsonl) names 27 programs
in nine of 28 sections. All 3,542 offline checks passed. The C driver
passed 2,215 key-vault and 8,146 queryable encryption steps. Four separate
predictions about named providers still differed. The deadline selection
passed 152 of 153 steps. One replica setup expired before the intended
delay. The two earlier standalone differences did not recur.
The new bundle matched a separate manifest generated under another
hash seed and an independently compiled coverage matrix byte for byte.
Use `encryption-prose` for focused checks. No Mako run.

**Machine and human OIDC projections**
(`795fef849568c115`, 19,515 histories, 4,944 rules, 2,394 documents).
All 3,547 offline checks and all 163 steps in 20 machine histories
passed. The ten-thread C pool shared a single callback across 1,000
reads. PyMongo passed 17 of 19 human programs. In the two local
variants of example 1.7 the URI-only error did not identify
`ALLOWED_HOSTS` and supplying a callback allowed client construction.
These checks stop before connecting. They do not establish how a
remote host would be handled. The [case index](inventory/oidc_prose.jsonl)
records all 34 numbered examples and flags the two Azure VM cases.
Authentication replies use a private peer. No identity service or
Mako validation ran.

**OpenTelemetry client observations**
(`814bcfeb77bed3d9`, 19,532 histories, 4,961 rules, 2,394 documents).
The three selections shared 3,558 passing offline tests. The C command
and selection suites passed 145 and 67 steps respectively, including
the checks for omitted context fields. The Java tracing selection
passed 63 of 69 steps. Eleven of 17 client programs passed. The other
six left two environment settings, separate getMore operation spans
and the two error-type comparisons unconfirmed. The explicit controls
for registration, payload capture and the outgoing command cursor ID
passed. All 15 numbered sections have [source links](inventory/trace_prose.jsonl).
The server exporter cases require 9.0 or later. No Mako validation ran.

**SOCKS5 connection examples**
(`0cebd0a0765fda8b`, 19,578 histories, 4,964 rules, 2,394 documents).
All 3,564 offline tests passed. The private [table exercise](inventory/socks_prose.jsonl)
passed 186 steps. Each of the eleven rows ran with and without
TLS using both configuration APIs. Both additional greeting checks
passed. The 46 serial deployments took 136 seconds. Repeating the
trace selection produced the same six differences. All 32 explicit
prose headings now intersect a rule. Of 3,611 candidate source lines,
2,105 still need direct citation review. These counts do not measure
behavioral completeness. No Mako validation ran.

**Validation timing and parallel proxy checks**
(`0cebd0a0765fda8b`, 19,578 histories, 4,964 rules, 2,394 documents).
The [timing review](timing.md) records the measured cost of repeated
whole-suite runs, with an offline command to audit any interval.
Shared phases carry their own timestamps. Private SOCKS deployments
now use the existing bounded worker pool. All 3,571 offline tests and
186/186 proxy steps passed, with the live selection taking 19.835s
versus 136.337s on the preceding harness. No Mako run.

**Generic database commands and live cursor continuation**
(`17f0a878f0f68d13`, 19,608 histories, 4,994 rules, 2,396 documents).
Both manifest generations agreed and all 3,578 offline tests passed.
The [21 published cases](inventory/generic_commands.jsonl) and eight
of nine additional controls passed on MongoDB 8.0.38. The isolated
selection passed 457 of 458 steps including deployment setup. On a
single-member replica set, Node driver 7.1.0 attached nearest from a
ReadPreference instance and omitted the field for its string spelling.
Both predictions are retained. The report replay found no unconfirmed,
blocked or unexamined steps. No Mako run.

**DBRef models, key validation and Extended JSON**
(`e398549c44306265`, 19,704 histories, 5,025 rules, 2,397 documents).
Both manifest generations matched and all 3,590 offline tests
passed. The [DBRef checks](interface.md#dbrefs-and-extended-json)
passed 32/33 MongoDB steps. The explicit null database survived
storage, but PyMongo decoded the value as a reference. All 19
published model examples and four explicit lookups passed.
Private C passed 66 of 71 programs and 104 of 109 calls, including
the 17 DBRef validation fixtures. Numeric $type, integer overflow
in both directions and the 100- and 200-level parser recommendations
differed. Both isolated reports replayed with no unchecked steps.
No Mako run.

**Selection, lag and latency windows**
(`c256282651a73fd1`, 19,862 histories, 5,037 rules, 2,532 documents).
The two manifest generations matched. All 3,598 offline checks
passed. The private C library passed all 174 programs and 687 calls,
including [150 fixed topology cases and seven round-trip checks](interface.md#server-choice-from-fixed-topology-descriptions).
The MongoDB selection passed 23 of 23 steps, including router setup
and the live nearest read. The PyMongo samples covered the seven
original averages and 22,100 in-memory choices across eight fixed
distributions. Both reports replayed with no unchecked steps.
No Mako run.

**URI conflicts, staleness and private C preparation**
(`efee816ef08ba071`, 20,029 histories, 5,059 rules, 2,532 documents).
Both manifest generations matched. All 3,607 offline tests passed.
[Maximum lag](interface.md#maximum-lag-across-uri-driver-and-router)
passed 97/97 MongoDB steps. Request metadata passed 176/177.
The existing oplog read matched the published alternative. All 14
new lag alternatives differed, including numeric width and minimum
checks. The URI parser accepted the four same-key TLS conflicts
that the driver rules reject. The other 232 URI programs, all 140
disclosure checks, 174 library programs and two count cases passed.
All six reports replayed without unchecked positions.
[Private C preparation](timing.md#focused-c-driver-checks) cut a
174-program repeat from 86.47 to 15.44 seconds. No Mako run.

**Driver prose and DNS deployment audit**
(`6699c1660c`, contract `0cebd0a0765fda8b`, 19,578 histories,
4,964 rules). All 3,571 offline checks passed. The [72 selections](validation/README.md#driver-prose-and-dns-deployments)
account for 149,845 matched, 920 failed and 45 unchecked MongoDB
steps plus 3,239 of 3,300 passing private programs. Preserve all
interruptions and both unchecked public comparisons. On the frozen
revision five isolated histories passed 246/246 steps including all
45 missed positions. The lock alternative disagreed and three
independent Node repeats exceeded the deadline. The revised
indexes withhold missed positions and reproduced byte for byte.
[Timings](timing.md#a-complete-mongodb-batch) separate the overlapping
groups from the 97-minute MongoDB invocation. No Mako run.

**Server discovery and monitoring phases**
(`b9533f9e41f64c1e`, 20,471 histories, 5,071 rules, 2,754 documents).
Both manifests matched. All 3,618 offline tests passed. The
[phase inventory](interface.md#discovery-and-monitoring-phases)
contributed 442 C programs. Of those, 399 passed. In 28 network
error phases the old topology version remained visible. In 15
replica set phases the required stale-primary message was missing.
All nine callback sequences passed. The full private library
selection passed 573/616 programs, with 43 cleanup calls after
failed comparisons left uncredited. The live selection checks
passed 23/23 steps. Both reports replayed. No Mako run.

**Availability and wire compatibility**
(`2f140fc421a9de1c`, 20,826 histories, 5,080 rules, 2,754 documents).
Both manifests matched and all 3,625 offline checks passed. Live
pool snapshots and topology events passed 45/45 and 36/36 MongoDB
steps respectively. Private C passed 835 of 971 library programs.
All [135 paired C predicates](interface.md#token-and-diagnostic-differences)
matched. The public programs retained 92 differences on incompatible
servers, 28 network tokens and 15 diagnostics. Correctly modeling the
empty hello as a network failure exposed another retained token in
a sixth monitor phase. One cleanup call remained unchecked. All three
reports replayed. No Mako run.

**Earlier monitor integration cases**
(`79baf0c4649c391e`, 20,831 histories, 5,083 rules, 2,754 documents).
Both manifests agreed. All 3,629 offline checks passed. The
[14 earlier cases](interface.md#earlier-integration-cases) include
three shorter schedules. In two MongoDB runs the C observer passed
249 of 252 monitor calls. It counted two Unknown events for the
shorter timeout where the published test asks for one. Two later
calls lack verdicts. PyMongo met both exact counts twice. All pool
checks except an existing network fault counter passed on the first
run (195/196). All 196 passed on repeat. Private C passed 836 of
972 library programs. The additional network token comparison passed.
All 4,255 calls received verdicts, with 136 differences. All five
reports replayed. No Mako run.

**UUID representations and subtype preservation**
(`b4e340f96f82fa65`, 20,859 histories, 5,087 rules, 2,754 documents).
The two manifests matched and all 3,633 offline checks passed.
The [UUID programs](interface.md#uuid-conversion-and-binary-subtypes)
passed 24/24 live steps and all eight C calls, including raw BSON
readback for each pair and all four binary encodings. Private
libbson prose passed 112 of 117 calls. Five existing Extended JSON
cases differed. Both reports replayed. No Mako run.

**Physical write sections**
(`257ce2ac91658526`, 20,867 histories, 5,088 rules, 2,754 documents).
Both manifests agreed and all 3,637 offline checks passed. The
[eight live C programs](interface.md#op_msg-write-sections) passed
356/356 calls with all 56 frames checked independently of command
monitoring, including two sequences for client bulk writes. The
six compression controls passed 93/93 calls. Both reports replayed.
No Mako run.

**Sharing planned coverage across offline checks**
(`257ce2ac91658526`, 20,867 histories, 5,088 rules, 2,754 documents).
Manifest and contract unchanged. All 3,639 offline checks passed.
Compared the 14 affected command views with separate command queries.
All shared projections matched. Both live selections again passed
449/449 calls and both reports replayed. The [measured command](timing.md#reusing-planned-coverage)
took 162.1 seconds after sharing coverage and deferring cycle scans,
down from 247.7 seconds. The complete pair of live runs had identical
binary hashes, history digests, witness counts and verdicts. No Mako run.

**Collection enumeration by topology**
(`a3f2f3a13b0d26cb`, 20,883 histories, 5,094 rules, 2,754 documents).
Both manifests agreed and all 3,643 offline checks passed. The
[four configurations](interface.md#collection-enumeration-by-topology)
checked 168 steps. Of these, 160 passed. Each configuration disagreed
with the public guidance on filtering capped names and forwarding
comments. All eight alternate predictions matched. Nothing was
skipped and the report replayed. No Mako run.

**Heartbeat error equality and exact event counts**
(`fdda19b115558dbe`, 20,883 histories, 5,096 rules, 2,754 documents).
Both manifests agreed and all 3,644 offline checks passed. All 252
steps in 24 monitoring histories ran and matched the main predictions,
including client disposal and final readback. The [separate check of the
published count](interface.md#one-type-change-and-two-error-reports)
still disagreed. The observer counted two distinct errors and one
type change. The reference report replayed. No Mako run.

**Database and index enumeration with shared fixture startup**
(`5254ebc6d28aac29`, 20,899 histories, 5,100 rules, 2,754 documents).
Both manifests agreed and all 3,648 offline checks passed. The
[database and index probes](interface.md#database-and-index-enumeration)
passed 46/46 steps including setup in 27.4 seconds. Three deployments
ran all 16 existing collection probes in 28.2 seconds with identical
history hashes, eight primary disagreements and eight matching
alternates. There were 38/46 passing steps after removing duplicate
setup calls. Both reports replayed. No Mako run.

**OP_MSG singleton and maximum-sized write pairs**
(`58c4693404206f98`, 20,902 histories, 5,101 rules, 2,754 documents).
Both manifests agreed. The first offline pass rejected an outdated
count of C transport programs. Check the three new names separately
and retain the original count for the others. All 3,650 tests then
passed. All 458 steps of 11 histories passed, including [one request
per write group](interface.md#one-round-trip-per-write-group) with
16 MiB inserts, replacements and exact delete filters. The report
replayed. No Mako run.

**Driver test plan index and measured catalog cost**
(`308d70c5a7eb57bb`, 20,902 histories, 5,101 rules, 2,754 documents).
The [source index](coverage.md#driver-test-plans) separates 42 test
plan headings from 32 explicit prose sections. At this checkpoint
12 examples cited their plans, 21 cited a linked file, seven cited
other material in the same family and two plans had no example.
Both manifests agreed, all 3,653 offline tests and 139 live steps
passed, and both reports replayed. With matching binary hashes,
[shared startup](timing.md#sharing-startup-across-catalog-checks)
took 28.246 seconds against 112.137 seconds on 16 deployments.
All 16 probe verdicts and eight alternates matched the baseline.
No Mako run.

**Snappy-only URI examples and a two-codec control**
(`c6b5c59250a4437b`, 20,907 histories, 5,103 rules, 2,754 documents).
Both manifests agreed. All 3,656 offline checks and the [five ping
histories](interface.md#compression-uri-examples) passed the normative
rule. The last published example still disagreed. With zlib first
in the client offer, both the wire and the server log showed Snappy
on the Snappy-only server and zlib on the two-codec control. The
report replayed and retained the public difference. No Mako run.

**Replay live evidence against the checked parent specification**
(`c6b5c59250a4437b`, 20,907 histories, 5,103 rules, 2,754 documents).
The manifest was unchanged and verified in full. All 3,659 offline
checks passed. [Immediate audits](timing.md#immediate-report-audit)
of the three saved reports preserved all 509 step results, the eight
collection differences and one disputed example. A separate process
confirmed all three verdicts in 85 seconds. Complete release audits
remain independent of this development option. No Mako run.

**Server certificate status with fresh responders**
(`af980fe013cb01d4`, 20,979 histories, 5,111 rules, 2,754 documents).
Both manifests agreed and all 3,665 offline checks passed. All
[72 Linux cases](interface.md#ocsp-for-the-tls-server-certificate)
passed on MongoDB, covering both key types and all three C settings.
The companion private URI suite matched 1,185 of 1,189 calls. The four
repeated tls and ssl key differences remain visible. Independent
replay confirmed both reports. No Mako run.

**SCRAM selection on private TLS standalones**
(`372180606c05efd5`, 21,007 histories, 5,115 rules, 2,754 documents).
Both manifests agreed, all 3,671 offline checks passed and all
[28 C client cases](interface.md#scram-mechanism-negotiation)
passed on MongoDB with immediate report replay. The counters distinguish
the initial speculative mechanism from the successful login. Both
configuration paths required the same C error class on denial. The
Unicode pairs use a fresh suffix. Iteration limits remain open.
No Mako run.

**Named indexes with equal keys and different comparisons**
(`282117d700cb45b8`, 21,016 histories, 5,122 rules, 2,754 documents).
Both manifests agreed. All 3,675 offline checks and all 3,112 live
collation steps passed. The separate run of the [nine new histories](interface.md#collated-indexes-with-identical-keys)
repeated 116 steps included in that total, covering both build
orders and both deletion targets. Both reports replayed. No Mako run.

**Check configuration member histories once per plan**
(`dfcd8504fbfc39e4`, 21,016 histories, 5,122 rules, 2,754 documents).
The two regenerated manifests were byte-identical to the prior
revision. The validator indexes 70 separately built schedules and
checks the complete plan, including BSON widths and key order. One
sampled compilation used 64.34 CPU seconds against 66.82 before, a
small change on a shared host. All 3,678 offline tests passed. Six
MongoDB selections replayed. Of 3,539 steps excluding 116 duplicates,
3,535 passed. The four shared option differences all matched their
independent predictions. Six other independent predictions differed.
No Mako run.

**Default read and write concern across 14 C methods**
(`8e022b4443d5ea2b`, 21,128 histories, 5,128 rules, 2,754 documents).
Both manifests agreed and all 3,683 offline tests passed. The
[112 helper programs](interface.md#read-and-write-concern-at-the-collection-api)
matched 282 of 288 steps. Four empty read concerns triggered local
argument errors and two count helpers inherited the configured level.
All six differences matched the separate C predictions in both runs.
The broader concern suite matched 349 of 355 steps including that
matrix. All 137 concern error steps and 439 snapshot steps passed.
The four reports replayed. No Mako run.

**C discovery from a secondary with one supplied address**
(`98fef23ca60d6705`, 21,134 histories, 5,131 rules, 2,754 documents).
Both manifests agreed. The first offline pass identified an obsolete
assumption that only catalog observers can share a voter group. After
requiring exact registration of each new observer, all 3,686 tests
passed. [Six secondary seeds](interface.md#writes-from-a-single-secondary-seed)
plus group setup passed 14 steps, with the elected roles verified on
both sides of each write. The catalog selection passed 46 of 46 and
collection enumeration reproduced eight differences in 46 steps.
All eight alternate predictions matched. Three reports replayed.
No Mako run.

**Unavailable seeds, minimum heartbeat spacing and recovery**
(`d01a7997f04f1504`, 21,137 histories, 5,134 rules, 2,754 documents).
Both manifests agreed. Offline discovery exposed a duplicate suite
name. After giving the selection a distinct name and checking for
collisions at startup, all 3,690 tests passed. The [three monitor
programs](interface.md#unavailable-seeds-and-monitor-recovery) passed.
Selection after five failed checks took 2.522 seconds and the pool
became ready again after a failed check and clear. The existing
heartbeat and C recovery suites passed 52 and 252 steps. The separate
C event-count prediction still differed. Three reports replayed.
See the [six-hour comparison](timing.md#two-six-hour-windows-after-changing-the-test-schedule)
for time spent on broad and targeted runs. No Mako run.

**Consecutive preferred-number intervals**
(`28e80082377d69c5`, 21,163 histories, 5,136 rules, 2,754 documents).
Both manifests agreed and 3,694 tests passed. On the [shared
constraint](interface.md#adjacent-preferred-intervals) 74 of 78 steps
passed. Both transports returned an R40 upper edge of 3,550 where
the two readings require a cut strictly between 3,255 and 3,450.
For the 80-interval R80 reading, the first lower edge was 975 instead
of 1,000. The separate 40-addition period passed on both transports.
The exact Renard selection reproduced 24 differences in 1,014 steps
and the scale controls four in 240. Three reports replayed. No Mako run.

**ObjectId generation, rollover and fork**
(`e657ad3e016cde45`, 21,169 histories, 5,140 rules, 2,754 documents).
Both manifests agreed. After deriving the time API count from the
expanded inventory all 3,697 tests passed. [Thirteen local programs](interface.md#generated-objectids-in-libbson)
checked 70 calls or grouped observations. The full counter period
passed. Only the public child-process prediction with an explicitly
cached PID differed. The C projection matched and parent cleanup passed.
The server ObjectId and calendar selections reproduced 12 of 36 and
5 of 84 differences, respectively. All 17 separate signed readings
matched. Three reports replayed. No Mako run.

**Caller-owned BSON after generic database commands**
(`89ac488d4bcf2d84`, 21,177 histories, 5,143 rules, 2,754 documents).
Both manifests agreed. After registering the new selection in the
CLI and checking all eight names in the compression inventory,
3,700 tests passed. [Generic commands](interface.md#caller-owned-command-bytes)
passed 148 steps, including 40 byte comparisons after success or
failure. All eight traces used embedded arrays. The separate
multi-entry sequence prediction differed on each. The bulk section
and compression controls passed 458 and 93 steps. Three reports
replayed. No Mako run.

**GridFS existing indexes, query options and first-write retries**
(`3a589649c9e136d3`, 21,196 histories, 5,152 rules, 2,754 documents).
Both manifests agreed. After separating an index operation from the
local error inquiries, 3,705 tests passed. [Catalog and find cases](interface.md#existing-gridfs-files-and-indexes)
passed 398 steps. Four independent checks differed. The C probe looked
up indexes for files with identity two or an ObjectId and left a basic
chunks index without a unique companion. Explicitly adding the latter
worked. After a duplicate-key error, repair and retry on the same
bucket passed. The prose and rejection controls passed 23 and 638
steps. Three reports replayed. No Mako run.

**Indexing request fields and walking symbolic values**
(`3a589649c9e136d3`, 21,196 histories, 5,152 rules, 2,754 documents).
All 3,709 offline tests passed on the unchanged manifest. The
[paired measurements](timing.md#indexing-declaration-evidence) reduced
the mean time for coverage generation by 20% and the handle walk by
41%. Each produced identical outputs. GridFS, command inputs and
SDAM monitors passed 398, 148 and 3 steps, respectively. The twelve
separate predictions differed as before. All three reports replayed.
No Mako run.

**Distinct values with and without indexes**
(`3ab8eab386d06842`, 21,292 histories, 5,162 rules, 2,757 documents).
Both manifests agreed and 3,714 offline tests passed. The
[distinct profile](interface.md#distinct-values-with-and-without-indexes)
matched 424 steps across 96 histories. All 16 independent document
projections differed on the indexed exceptions. Views and collation
passed 205 and 3,112 steps, with two separate differences on views.
All three reports replayed. No Mako run.

**Missing projections, key order and distinct arguments**
(`287740b0d3571298`, 21,302 histories, 5,178 rules, 2,758 documents).
Both manifests agreed and 3,719 tests passed. Eight
[projection histories](interface.md#covered-projections-and-missing-keys)
passed 664 steps including execution statistics. All 168 independent
checks differed. The alternate predicted equivalent work for either
key order in 120 cases and a different document in 48. Distinct
syntax, values and hints passed 440 steps with the same 16 separate
differences. The two projection controls passed 193 and 69 steps.
All four reports replayed. No Mako run.

**Concurrent coverage and manifest export**
(`287740b0d3571298`, 21,302 histories, 5,178 rules, 2,758 documents).
The [timed exports](timing.md#exporting-coverage-while-producing-the-manifest)
produced identical files under two hash seeds. Mean wall time fell
by 19%. All 3,721 offline tests passed. The four projection and
distinct suites again passed 1,366 primary steps. All 184 separate
predictions differed as before and all four reports replayed.
No Mako run.

**Signed date columns and timezone argument validation**
(`615c4f22353c35d7`, 21,324 histories, 5,184 rules, 2,758 documents).
Both manifests agreed and 3,726 tests passed. Six selections checked
all 2,840 steps. The primary reading passed 2,693. Of the 147 failures,
145 matched separate predictions, including all seven original
[pre-epoch displacements](interface.md#subsecond-displacement).
Both earlier predictions missed the two combined Z cases. Separate
[zone validation](interface.md#calendar-input-fields) predicted 40485
on all 22 fresh invocations including the repeated projections and
null or missing input. All six reports replayed. No Mako run.

**Numeric metadata in existing GridFS files**
(`c647fb216876ff61`, 21,372 histories, 5,191 rules, 2,758 documents).
Both manifests agreed and 3,730 offline tests passed. The
[numeric representation suite](interface.md#numeric-metadata-in-existing-gridfs-files)
passed 938 steps. Of 38 independent GridFS requirements, 36 differed
on opening a non-Int32 chunk size and two on reading a positive
Decimal128 length. Rewriting just the metadata widths restored
ordinary downloads in all controls. Existing file, stream and catalog
checks passed 537, 440 and 398 steps, with four separate catalog
differences. All four reports replayed. No Mako run.

**Strict count annotations and schema errors**
(`7cfbc08ddc90d437`, 21,416 histories, 5,197 rules, 2,758 documents).
Both manifests agreed and 3,733 offline tests passed. The
[strict reads](interface.md#strict-api-field-boundaries) matched
334 of 342 steps. All eight other replies matched the independent
interpretations of count on raw and C requests. The missing namespace
produced code 6371205. The three other fields retained the count.
All 277 count control steps and all 234 cursor control steps passed.
Three reports replayed. No Mako run.

**Stable API declarations and unsupported URI options**
(`b0b0a7d514f88f64`, 21,464 histories, 5,198 rules, 2,758 documents).
Both manifests agreed and 3,736 tests passed. All 48
[URI and API setting combinations](interface.md#stable-api-settings-in-connection-strings)
matched in 136 steps, including the initial warning counts.
The ping and driver setting controls passed 11 and 917 steps.
All three reports replayed. No Mako run.

**First matching element in find projections**
(`b02cdeacd5b104b1`, 21,528 histories, 5,203 rules, 2,759 documents).
Both manifests agreed and 3,741 tests passed. The
[31 published examples and cursor continuation](interface.md#first-matching-element-in-a-find-projection)
passed 193 steps on raw commands and C calls. Three controls
passed 926 steps with all 168 independent covered index
differences retained. All four reports replayed. No Mako run.

**Timing of DNS rejection for conflicting seed list settings**
(`de2f1c19a693bf82`, 21,534 histories, 5,204 rules, 2,759 documents).
Both manifests agreed and 11 focused tests passed. The
[constructor comparisons](interface.md#initial-dns-discovery)
matched both TXT-only controls. All four explicit URI conflicts
differed on lookup order and matched the separate release prediction.
All 65 discovery programs passed. Four TLS option and one ObjectId
difference also matched separate programs. The comparison index
now verifies these local pairs. All four private reports replayed.
No Mako run.

**Extended JSON reader limits and query forms**
(`acbcf03de193a567`, 21,543 histories, 5,207 rules, 2,759 documents).
Both manifests agreed and 18 focused tests passed. The
[private reader programs](interface.md#dbrefs-and-extended-json)
matched 121 of 126 calls. The five public differences on numeric
`$type`, integer range and depth each matched the independently
specified release diagnostic on identical input. The four nearby
controls also passed. The private report replayed. No Mako run.

**C conversion of five excluded BSON corpus cases**
(`ffe5e5e033d91c1b`, 21,549 histories, 5,210 rules, 2,759 documents).
Both manifests agreed and 3,746 tests passed. In the
[private corpus](interface.md#direct-bson-and-extended-json-conversion),
2,149 of 2,154 programs passed. The five public differences matched
separate release predictions. The numeric date control verified the
exact bytes. Four private controls retained 14 differences. MongoDB
passed 132 storage and 193 projection steps. All seven reports
replayed. No Mako run.

**Isolated validation switches and non-string collection names**
(`a1b999e6fd677896`, 21,559 histories, 5,213 rules, 2,759 documents).
Both manifests agreed and 3,749 tests passed. All 118
[diagnostic value steps](interface.md#diagnostic-option-values)
matched. The two controls retained ten binary option differences
and three independent prediction differences across 448 steps.
All three reports replayed. No Mako run.

**Authenticated currentOp and an idle peer**
(`dbc0509ccd7fba94`, 21,560 histories, 5,216 rules, 2,759 documents).
Both manifests agreed and 3,752 tests passed. The
[currentOp access checks](interface.md#access-to-active-and-idle-operations)
passed 26 steps. The two security controls passed 519 primary steps,
with six independent session differences retained. All three reports
replayed. No Mako run.

**First differences and option controls in one report**
(`dbc0509ccd7fba94`, 21,560 histories, 5,216 rules, 2,759 documents, unchanged).
The [checkpoint tool](../../../tests/mongodb/contract/checkpoint_report.py)
reconciled the full audit at `6699c1660c`. Of 488 first differences,
343 had a second match, 39 had two mismatches and 106 lacked a second
verdict. Later differences accounted for another 432 positions.
All 31 focused tests passed. The [archive check](timing.md#reading-historical-checks)
matched all 802 selected files. This changes reporting only. No Mako run.

**Full and explicit date and number grids**
(`52c90924afb916ed`, 21,754 histories, 5,222 rules, 2,764 documents).
Both manifests agreed. All 3,759 offline tests and all 1,846 steps
of the [calendar grids](mongo80/calendar_grids.py) passed. In the prior
gap suite 151 of 155 steps matched. Four differences on the first
occupied point of a second partition and five independent prediction
differences remain. Both reports replayed. No Mako run.

**Reconfiguration on a secondary**
(`daac6724c65ce194`, 21,758 histories, 5,227 rules, 2,767 documents).
Both manifests agreed and all 3,762 offline tests passed. All 64
[secondary reconfiguration](interface.md#reconfiguration-on-a-secondary)
steps matched, including both force values and both term variants.
Stepdown and topology controls passed 201 steps. In the administrative
suite 224 of 232 steps matched. The two binary force inputs and six
later observations still differ. All four reports replayed. No Mako run.

**Router backup lock during refinement**
(`08787b9a832da1a7`, 21,759 histories, 5,232 rules, 2,768 documents).
Both manifests agreed and 3,767 tests passed. All 29 [refinement
checks](interface.md#backup-locks-during-shard-key-refinement) and 113
control steps passed. All three reports replayed. The initial draft
assumed a single address in the compound index result and a mandatory
positive error code. The index contract now checks every voter once.
The release test requires command failure and the DDL message, while
libmongoc explicitly allows a missing or zero code. The schedule keeps
both message and status checks. No Mako run.

**API version requirement and authenticated client**
(`f7c097da4be82bcd`, 21,765 histories, 5,242 rules, 2,771 documents).
Both manifests agreed. After updating two process doubles to check
the test switch stays off by default, all 3,771 tests passed. All
131 [version requirement](interface.md#requiring-api-version-one)
steps passed on isolated standalone, replica, routed and authenticated
deployments. All 2,451 control steps matched. Four of five separate
source predictions on API commands still differed. All three reports
replayed. No Mako run.

**Driver and bucket review topics**
(`f7c097da4be82bcd`, 21,765 histories, 5,242 rules, 2,771 documents, unchanged).
The review index separates consecutive bucket intervals, collection
listing and continuation, per-call and inherited read concern, and
ObjectId generation across a fork. Unknown rules keep their review
marker. All 29 focused report tests passed. No endpoint run.

**Changes between reference audits**
(`f7c097da4be82bcd`, 21,765 histories, 5,242 rules, 2,771 documents, unchanged).
The [comparison](../../../tests/mongodb/contract/reference_changes.py)
checks both revisions against their own manifests. It separates new,
removed, edited and identical histories, including withheld positions.
All 24 focused tests passed. Replaying the previous audit against
itself gave exactly 920 repeated MongoDB steps and 61 repeated C
programs. No endpoint run.

**Direct and discovered replica members in the C driver**
(`dfbab94232f2036e`, 21,773 histories, 5,246 rules, 2,771 documents).
Both manifests agreed and all 3,780 offline checks passed. All
152 [member steps](interface.md#discovery-from-one-or-two-replica-seeds)
matched including the eight new C clients. The raw sync-source
comparison on the primary still differed. The four callback controls
passed all 64 steps. Both selections replayed. No Mako run.

**Stable field and checkpoint readers**
(`dfbab94232f2036e`, 21,773 histories, 5,246 rules, 2,771 documents, unchanged).
The stable and strict reports now select the same comparisons from
the frozen rule inventory. Withhold interrupted positions in every
stable field projection. The checkpoint reader can resolve the current
option definitions with no external Python path. All 28 focused tests
passed. The two frozen revisions reconciled 3,376 and 3,386 stable
sites respectively. No endpoint run.

**Discovery and driver audit**
([21,416 histories at `7d8cd2afcc`](validation/README.md#discovery-and-driver-programs)).
The frozen contract `7cfbc08ddc90d437` had 5,197 rules and 3,733
offline checks. All 72 selections finished. Every MongoDB step had
a verdict. Of 155,542 primary steps, 154,588 matched and 954 differed.
Of 4,482 private programs, 4,275 matched. All nine derived indexes
reproduced byte for byte. Keep later changes, including API enforcement
and replica discovery, separate from this result. No Mako run.

**Rules without full evidence**
([21,416 audited histories](validation/discovery-rules.md),
revision `7d8cd2afcc`). Reconciled 8,831 missed rule checks across
497 rules against their original locations and totals. Of the 221
rules with no passing evidence, 32 have no direct or related decision
in the frozen ledger. All 32 focused reporting tests passed and two
hash seeds reproduced the same index. No endpoint run.

**Typed log comments on rotation**
(`f25619f0b9ab294a`, 21,783 histories, 5,250 rules, 2,771 documents).
Both manifests agreed and all 3,790 offline checks passed. All 40
[C comment steps](interface.md#bson-comments-during-file-rotation) and
48 raw diagnostic steps matched. The raw type tests passed 13/14.
The binary comment matched the generic prediction and changed the log,
contrary to the command-specific refusal and file condition. The
default rotation cases still matched 11/15 with four missing comments.
All four selections replayed. No Mako run.

**Effects of executing a delete with a binary limit**
(`cbeb71d35d2de765`, 21,789 histories, 5,254 rules, 2,771 documents).
Both manifests agreed and all 3,794 offline checks passed. The write
boundaries passed all 158 steps. The type cases passed 678 of 684.
Both raw and C results differed on the binary limit, intervening read
and retry count. The separate effects of execution matched in all six
cases. Legal limits zero and one give the same outcome for this unique
selector. Both selections replayed. No Mako run.

**Strict API moves with an independent C observer**
(`5b68bf67b332d201`, 21,793 histories, 5,263 rules, 2,771 documents).
Both manifests agreed and all 3,798 offline checks passed. The
[exclusion cases](interface.md#strict-api-and-database-ownership)
matched 336 of 342 steps. The strict raw move and both strict C
moves succeeded and the three catalog reads showed east. All six
independent execution checks matched. The separate shard map check
still differed. Strict enableSharding was refused with 323 on the
same clients. The report replayed. No Mako run.

**Backup lock defaults and observations during a missed deadline**
(`447149d43536e8ac`, 21,796 histories, 5,270 rules, 2,771 documents).
Both manifests agreed and all 3,802 offline checks passed. The
[backup cases](interface.md#backup-lock-timeout-profiles) passed
353 of 370 steps. Twelve type checks differed and all twelve separate
enabled outcomes matched. Both 250 ms limits went unanswered for
ten seconds. With the timeout omitted or the documented 90,000 ms
supplied under either spelling, no response arrived in 120 seconds.
In all five cases one worker was still waiting for a lock before
abort. All 26 operation access steps passed. Both reports replayed.
No Mako run.

**Literal OIDC constructor and parser inputs**
(`c3dc06ea1552d30e`, 21,802 histories, 5,274 rules, 2,771 documents).
Both manifests agreed and all 3,807 offline checks passed. All
38 [private SRV programs](mongo80/dns_srv.py) and 183 C calls
matched, including ten calls with the two URI schemes. All 163
machine profile steps matched. The [human cases](mongo80/oidc_human.py)
passed 18 of 21. The URI-only configuration error did not identify
the setting. With a callback, both loopback and literal SRV clients
were constructed. The latter ran in an isolated process with network
access blocked. Neither submitted a find or invoked the callback.
All three selections replayed. No Mako run.

**Typed CRUD declarations and option bindings**
(`f57a6ebcff920af9`, 21,802 histories, 5,274 rules, 2,771 documents).
The two pinned [CRUD documents](interface.md#driver-crud-declarations)
supply 20 method signatures, 236 fields, five enum values and 102
lines with uppercase modal terms inside declarations. The
[receiver table](coverage.md#crud-driver-signatures) distinguishes
177 current option positions, six deprecated, 27 for later servers
and one invalid sort. Final calls in 109 published programs
exercise 20 of 32 bindings and 60 option positions, counting nested
models. Both manifests agreed. All 3,813 offline checks and all
345 steps in the CRUD program selection passed. Replay agreed.
No Mako run.

**Cursor ids at a reached positive limit**
(`5bdc98c0b2d6f110`, 21,827 histories, 5,281 rules, 2,771 documents).
An initial [cursor trial](mongo80/limit_cases.py) at
`b581581aaa600fa4` predicted a live id. Twelve raw ids were
zero and six C traces ended one event earlier. That blocked
56 subsequent positions. In the revised histories the cleanup
controls run with one document remaining. The exact boundary
tests both exhaustion and the driver's live-id rule without
depending on a disputed id. All 1,004 read steps and 552 cursor
steps matched the exhaustion model. The 12 live-id, three C
continuation and six adjusted batch-size comparisons all differed.
The C callbacks confirmed closure on the last row. Of 81 separate
read predictions, 20 matched. Both selections replayed, both
manifests agreed and all 3,817 offline checks passed. No Mako run.

**Optional arguments on eight read and aggregate operations**
(`6ba37e86c8788104`, 21,979 histories, 5,291 rules, 2,771 documents).
[Set and omit controls](interface.md#matched-crud-arguments)
cover the 76 current and deprecated positions on all eight reads.
All 290 steps passed, including the four removed-field errors and
oplogReplay controls. Both ordinary aggregate cursor loops omitted
the recommended deadline on getMore. The two separate comparisons
therefore differed. All 345 published program steps passed.
Both selections replayed and both manifests agreed. All 3,822
offline checks passed. No Mako run.

**Collection writes, command rejection and item errors**
(`1b8d0e36850307b6`, 22,111 histories, 5,300 rules, 2,772 documents).
[Ten write operations](mongo80/crud_writes.py) add 63 positive
option contrasts and one negative contrast. The raw and C controls
confirm a command error 9 for sort with multi and a raw error reply
on the C result. A missing array binding in update gives an indexed
item error 2. All 686 argument steps, 345 published program steps
and 129 CRUD option steps passed. The two await recommendations
and one error-array interpretation differed. All three selections
replayed, both manifests agreed and all 3,825 offline checks passed.
No Mako run.

**Complete single-option schedule for the CRUD declarations**
(`5cd9898975daa910`, 22,207 histories, 5,306 rules, 2,772 documents).
[Two bulk APIs](mongo80/crud_bulk.py) add ten operation options
and 34 per-model options. The combined selection now covers all
183 current or deprecated positions and the separate multi-sort
rejection. The 368 C histories and 12 raw controls passed all
1,612 primary steps. Two await recommendations and the C error
array description still differed. The CRUD option, collection
bulk, bulk API and published program selections passed their
153, 485, 747 and 345 steps. All five selections replayed. Both
manifests agreed and all 3,828 offline checks passed. No Mako run.

**Verify complete histories for both sides of a CRUD argument**
(`05d9ee0f6aaf254e`, 22,207 histories, 5,307 rules, 2,772 documents).
Separate 26 future positions from the explicit count exclusion.
Require the later and excluded fields absent on the 368 monitored
application commands. The [argument audit](../../../tests/mongodb/contract/crud_report.py)
reconstructs the pair and raw control schedules, verifies the
frozen selection and links the two positions per argument.
All 183 eligible option pairs and the separate rejection pair
passed, with 1,612 primary steps and three independent differences.
Collection bulk and published CRUD also passed all 485 and 345
steps. All three reports replayed, both manifests agreed and all
3,832 offline checks passed. No Mako run.

**Mixed supplied and generated insert identifiers**
(`494ea41c93c6807f`, 22,209 histories, 5,309 rules, 2,772 documents).
Two [insertMany batches](mongo80/generated_ids.py) require distinct
ObjectIds around a supplied integer. Verify command field order and
bind each identifier across readback. Add the corresponding CRUD
prose to the checks on other insert helpers and on error details
and offsets. Generated identifiers, insert validation and collection
bulk passed 42, five and 485 steps. All reports replayed, both
manifests agreed and all 3,833 offline checks passed. No Mako run.

**Preserve error details across commands in one collection bulk**
(`2538e3d49bd8b393`, 22,211 histories, 5,310 rules, 2,772 documents).
For [ordered and unordered writes](mongo80/collection_validation.py)
require the exact bound error payloads and messages at the original
positions. Inspect the attempted command groups and read back every
surviving change. Link the name requirements to their typed handle
and BSON string checks, keeping unsupported C string inputs separate.
Insert validation, collection bulk, name validation and both namespace
selections passed 53, 485, 34, 612 and 680 steps. All five reports
replayed. Both manifests agreed and all 3,835 offline checks passed.
No Mako run.

**Explicit cursor setters and the signed option conversion**
(`67f3141752d65005`, 22,221 histories, 5,312 rules, 2,772 documents).
[Ten setter sequences](mongo80/setter_mapping.py) distinguish
explicit zeroes, omission, a negative limit and independent batch
sizes. Require exact rows at each step. A zero initial batch binds
the live id across two commands in one call. The published signed
conversion agreed at three first advances and differed at seven.
The read and cursor selections share those ten histories. They
passed 1,381 and 929 primary steps with 23 of 91 and three of ten
separate predictions matched. Both reports replayed, both manifests
agreed and all 3,838 offline checks passed. No Mako run.

**Empty insertMany sequences**
(`f9ce4a11b5e7e2e5`, 22,227 histories, 5,313 rules, 2,772 documents).
For all three [ordering choices](mongo80/insert_details.py) and
two acknowledgement modes pass a non-null array of length zero.
Require a collection error, no command and correct recovery on
another insert. Insert validation, generated identifiers, collection
bulk and CRUD arguments passed 83, 42, 485 and 1,612 steps. The
same three separate CRUD predictions differed. All four reports
replayed, both manifests agreed and all 3,839 offline checks passed.
No Mako run.

**Null upsert identifiers and the replacement comparison point**
(`9e55179b43e00d4d`, 22,251 histories, 5,323 rules, 2,774 documents).
The first [null-key trial](mongo80/null_upserts.py) assumed zero
changes for a repeated replacement. Six command or driver checks
differed. Preserve the final-field prediction alongside an input
comparison based on the release examples. With the same stored
values, only an identical input including the key first counted
zero. Upsert and replacement checks passed 181 primary steps.
Two of 12 final-field predictions matched. Published updates,
CRUD arguments, bulk API and collection bulk passed 120, 1,612,
747 and 485 primary steps. The three separate CRUD differences
remain. Of the 1,372 changed prior digests, all matched the previous
manifest when compiled under its original rule text and citations.
All five reports replayed, both manifests agreed and all 3,843
offline checks passed. No Mako run.

**Review driver text inside and outside the declarations**
(`a0a3ee8a6e584625`, 22,251 histories, 5,324 rules, 2,774 documents).
The [review ledger](driver-review.md) classifies all 236 matching
lines in the two CRUD documents and the find command specification.
The complete inventory includes 3,857 candidates across 92 documents.
On the unacknowledged collection bulk deleteMany path both hint forms
were sent, contrary to a literal unconditional refusal. All 26 private
C programs and their 56 calls passed. MongoDB matched all 108 hint,
181 upsert and 1,612 argument steps. Separate predictions matched
zero of two, two of 12 and zero of three. All four reports replayed,
both manifests agreed and all 3,848 offline checks passed. No Mako run.

**Check both drop-index names and multi-page index enumeration**
(`76e25e7f4bee5993`, 22,259 histories, 5,328 rules, 2,774 documents).
The [driver review](driver-review.md) now covers 570 of 3,857 flagged
source lines. MongoDB matched all 121 index steps. Both C drop helpers
sent the star selector and removed both secondary indexes. The separate
single-index refusal predictions disagreed twice. Named controls kept
one secondary index. All four private C programs checked the initial
listIndexes and two continuations, with and without explicit batch size
and comment. Both reports replayed, both manifests agreed and all
3,850 offline checks passed. No Mako run.

**Check the 10,000-session boundary, expiry and rejected cleanup**
(`53d1462a697637d1`, 22,267 histories, 5,333 rules, 2,774 documents).
The [driver review](driver-review.md) now covers 777 of 3,857 flagged
lines in 17 documents. An isolated replica acknowledged one ping on each
of 2, 10,000 and 10,001 simultaneously held explicit sessions. Client
shutdown returned each UUID once, with a second cleanup batch only in
the last case. All 68 deployment steps passed. Five private C programs
with 35 calls distinguished one-minute from two- and thirty-minute
timeouts and exercised rejected cleanup. They passed. Both reports
replayed, both manifests agreed and 3,853 offline checks passed. The
internal order of pruning stale sessions is still open. No Mako run.

**Separate direct Decimal128 construction from aggregation conversion**
(`7062e69df837e019`, 22,674 histories, 5,342 rules, 2,774 documents).
The [driver review](driver-review.md) covers 869 of 3,857 flagged lines.
Both forms of the C constructor agreed on all 1,056 corpus strings,
including 131 rejections. Seven shortened byte counts and one extra
formatter input differed. The eight independent C release predictions
matched. Including earlier cases, 3,906 of 3,919 BSON prose calls and
2,149 of 2,154 direct corpus calls matched. MongoDB matched 987 of 995
decimal steps. Four inputs differed on both paths. All eight also
satisfied the separate rounding-toward-zero prediction. All three
reports replayed, both manifests agreed and 3,857 offline checks passed.
No Mako run.

**Distinguish Extended JSON binary and DBRef handling**
(`f943e9f5452f94f0`, 22,718 histories, 5,346 rules, 2,774 documents).
The [driver review](driver-review.md) covers 951 of 3,857 flagged lines.
All 44 added C checks agreed on Base64 padding and embedded reference
handling. Across the suite 3,950 of 3,963 calls matched. The separate
typed observer matched 32 of 33 steps against MongoDB. Its implicit
decoder still accepted a null database as a typed reference. Both
reports replayed, both manifests agreed and 3,859 offline checks passed.
No Mako run.

**Separate the retry request ID from the clocks carried by a read**
(`6db4d62e576fa20c`, 22,756 histories, 5,349 rules, 2,774 documents).
The [driver review](driver-review.md) covers 1,076 of 3,857 flagged
lines, including retryable reads, writes and backpressure. The private
C checks matched 152 of 166 retry-clock calls. The 14 differences
were on the retry. The 14 corresponding 2.6.1 predictions matched,
including the next operation and cleanup. All five implicit retry
controls passed. MongoDB matched 74 of 76 retry-sequence steps and both
independent error predictions. All three reports replayed, both manifests
agreed and 3,863 offline checks passed. No Mako run.

**Check clock gossip on an actual replica after an independent insert**
(`0959019912de58a4`, 22,762 histories, 5,353 rules, 2,774 documents).
The [driver review](driver-review.md) covers 1,098 of 3,857 flagged
lines. Across all six combinations of read concern and session, the
controlled failure advanced the cluster clock. The retry used a new
request ID and retained the earlier signed clock. MongoDB and the C
driver matched 64 of 70 steps. All six separate C release predictions
matched the same observations. The report replayed, both manifests
agreed and 3,866 offline checks passed. No Mako run.

**Cover typed URI values and separators without connecting**
(`f02b7f6146c314db`, 22,811 histories, 5,363 rules, 2,774 documents).
The [driver review](driver-review.md) covers 1,188 of 3,857 flagged
lines. All nine legacy Boolean spellings produced the required warnings
both plain and escaped. Of 49 new private programs 48 matched. One
invalid user-info prediction differed and its C release counterpart
matched. The four private suites matched 1,968 of 1,973 calls. MongoDB
matched all 917 driver settings steps. All five reports replayed, both
manifests agreed and 3,870 offline checks passed. No Mako run.

**Distinguish SRV service validation from target discovery**
(`bcf35844cbd2c221`, 22,837 histories, 5,367 rules, 2,774 documents).
The [driver review](driver-review.md) covers 1,383 of 3,857 flagged
lines. Across seven private suites 645 of 657 calls matched. Eight new
service rejections and four DNS ordering differences had matching C
release controls. No public DNS lookup was needed. One redacted TLS
observation differed in the first SOCKS run (185 of 186 steps). An
unchanged repeat passed all 186. Both manifests agreed, all reports
replayed and 3,874 offline checks passed. No Mako run.

**Separate transaction rejection semantics from exact diagnostic text**
(`484e61f11a7923c9`, 22,866 histories, 5,378 rules, 2,774 documents).
The [driver review](driver-review.md) covers 1,559 of 3,857 flagged
lines. Across 30 transaction rejection and control histories the driver
matched 495 of 518 steps. All 23 differences were diagnostic wording,
all 23 release predictions matched and subsequent state checks passed.
Transaction defaults matched all 20 steps. Both manifests agreed, both
reports replayed and 3,878 offline checks passed. No Mako run.

**Bracket the GridFS completion time and distinguish omitted metadata**
(`e20c150108250265`, 22,878 histories, 5,383 rules, 2,774 documents).
The [driver review](driver-review.md) covers 1,666 of 3,857 flagged
lines. All twelve streams persisted an uploadDate within the close
interval. Writes after close failed and the bytes stayed intact. Of 211
steps four differed on missing metadata. All four C release checks
matched an empty document. The catalog matched 398 of 398 steps and
none of four independent probes. Both reports replayed, both manifests
agreed and 3,881 offline checks passed. No Mako run.

**Test deferred change stream validation in each public watch helper**
(`fb4f0b96b8a0af26`, 22,905 histories, 5,386 rules, 2,775 documents).
The [driver review](driver-review.md) covers 1,764 of 3,857 flagged
lines. The three watch scopes pass unknown image modes to the server,
resolve inherited and explicit read concern and preserve the complete
opening error across next. Both reports replayed with all 205 opening
and 144 position steps matched. The two manifests agreed and 3,884
offline checks passed. No Mako run.

**Compare read preference wire requirements with the tag array declaration**
(`b848fd391499075d`, 22,969 histories, 5,395 rules, 2,775 documents).
The [driver review](driver-review.md) covers 1,917 of 3,857 flagged
lines. For four primary-eligible modes both find and count accepted
unknown fields. All 20 strict failures involved empty lists or mixed
lists including a wildcard. All 20 permissive predictions matched.
Both primary wildcard controls matched the release compatibility test
and differed from strict omission. The tag suite matched 180 of 200
steps and request metadata matched 176 of 177. Both reports replayed,
both manifests agreed and 3,887 offline checks passed. No Mako run.

**Audit CRUD arguments and isolate replica cleanup from API verdicts**
The [reference checkpoint](validation/bindings-checkpoint.md) covers all
22,251 histories at `076f0d98e9`. Of 5,324 scheduled rules, 4,809 passed
at every site, 285 at some and 230 at none. All 74 reports reconciled.
One replica failed to stop after unfreeze. The isolated rerun reproduced
this after all 16 steps matched. Waiting for the primary after the last
scored step gave three clean repetitions. The reconfiguration suite
at `b848fd391499075d` passed all 64 steps and the report replayed.
All 3,889 offline checks passed. No Mako run.

**Verify the default single-threaded server-selection scan**
(`7e77db2a0c99f2b5`, 22,970 histories, 5,396 rules, 2,775 documents).
The [driver review](driver-review.md) covers 2,083 of 3,857 flagged
lines and distinguishes the CMAP observer from the C client pool. With
a local failed stream setup, the default and explicit true both invoked
the factory once without waiting. Explicit false allowed a second scan.
The library suite matched 4,126 of 4,262 calls. MongoDB matched all
189 pool settings steps. Both reports replayed, two manifests agreed
and 3,890 offline checks passed. No Mako run.

**Measure effective discovery settings before the first connection**
(`57d20f987e5ac3f2`, 23,003 histories, 5,400 rules, 2,775 documents).
The [driver review](driver-review.md) covers 2,230 of 3,857 flagged
lines. All 33 new programs matched. Read single-client and pool
defaults, explicit overrides and effective zero values before checkout.
The library suite matched 4,225 of 4,361 calls. MongoDB matched all 63
heartbeat and topology steps. The first harness snapshot was invalidated
by a test correction. The rerun passed 3,893 offline checks, replayed all
three reports and used two agreeing manifests. No Mako run.

**Check idle socket selection on the wire and through server changes**
(`bf2dd74eabc05bf7`, 23,015 histories, 5,403 rules, 2,775 documents).
The [driver review](driver-review.md) covers 2,371 of 3,857 flagged
lines. Twelve single-client conversations matched all 54 calls. An
internal ping reused the socket on success. A rejection or close
triggered Unknown, one new greeting and a successful second read with
retries disabled. The heartbeat outage checks matched all 21 calls
and MongoDB matched all 64 discovery steps. All three reports replayed,
two manifests agreed and 3,895 offline checks passed. No Mako run.

**Trace cursor and transaction ownership after a proxied disconnect**
(`c5925e01cde8a510`, 23,021 histories, 5,411 rules, 2,775 documents).
The [driver review](driver-review.md) covers 2,549 of 3,857 flagged
lines. Close either of two sockets on the same service. The sibling
cursor drained and the sibling transaction committed. The disconnected
cursor disappeared. For transactions the router counted one abort,
currentOpen fell by one and only the surviving insert persisted.
The release test uses the abort counter. Immediate disappearance from
the local idleSession listing was a stronger independent prediction
and differed in all four cases. MongoDB matched all 179 primary steps.
The report replayed, two manifests agreed and 3,899 offline checks
passed. No Mako run.

**Check default C driver log output against a live standalone**
(`0ae5db21b401058f`, 23,031 histories, 5,417 rules, 2,775 documents).
The [driver review](driver-review.md) covers 2,724 of 3,857 flagged
lines. All ten new output programs passed. They check both standard
streams, new and existing files, the open warning and stderr fallback,
filtering and programmatic override. MongoDB matched all 3,227 steps.
The private settings and redaction programs matched all 364 calls.
All reports replayed, two manifests agreed and 3,902 offline checks
passed. No Mako run.

**Attribute implicit and explicit operation timeout counters**
(`e13f8b5f1c83fcd9`, 23,035 histories, 5,419 rules, 2,776 documents).
The [driver review](driver-review.md) covers 2,870 of 3,857 flagged
lines. On four measured workloads an explicit limit equal to the 1 ms
default charged the operation counter. Omission charged the cluster
counter. Successful controls and the reset changed neither. MongoDB
matched all 477 read-limit and 34 socket steps. Eleven existing
independent interpretations of snapshot waits and unauthenticated
defaults differed. Both reports replayed, two manifests agreed and
3,904 offline checks passed. No Mako run.

**Separate URI parsing and authentication at handshake**
(`5de041b528c6c699`, 23,106 histories, 5,427 rules, 2,776 documents).
The [driver review](driver-review.md) covers 3,128 of 3,857 flagged
lines. The C driver accepted all 63 new predictions for parsing local
URIs and matched 112 of 112 mechanism handshake calls. A database path
or an explicit source alone did not initiate authentication. Five of
1,530 URI checks and three of 116 metadata checks still differ,
including two interrupted peer conversations. All 163 MongoDB protocol
steps passed. All reports replayed, two manifests agreed and 3,906
offline checks passed. No Mako run.

**Observe server names and required analyzer configuration**
(`4306058fe85b698b`, 23,116 histories, 5,431 rules, 2,776 documents).
The [driver review](driver-review.md) covers 3,355 of 3,857 flagged
lines. With no shared analyzer installed, the required setting rejected
both client and pool setup before dispatch. Omission and false succeeded
in decryption-only mode. Both type errors were distinct. The private
OpenSSL server observed the selected DNS name or IPv4 literal once on
each successful handshake. All 120 setting and 55 vault namespace steps
and all 286 local TLS calls passed. All reports replayed, two manifests
agreed and 3,908 offline checks passed. No Mako run.

**Check function detection against monitored writes**
(`5e59b67b8dbc7a7b`, 23,152 histories, 5,437 rules, 2,776 documents).
The [driver review](driver-review.md) covers 3,410 of 3,857 flagged
lines. Thirty-six local process profiles cover nine sets of environment
variables and four monitoring mode choices. Each issued an insert and
delete against MongoDB. Of 315 steps including the baseline, 311 passed.
With only FUNCTION_NAME set the public rule predicts polling and the
release predicts streaming for default and automatic monitoring. All
four independent checks agreed with the release. The report replayed,
two manifests agreed and 3,910 offline checks passed. No hosted function
or Mako run.

**Resolve typed references across every pinned unified case**
(`84a8f831f57f7796`, 23,152 histories, 5,437 rules, 2,776 documents).
The [static review](completion.md#driver-prose-and-source-review)
checks 7,850 entity declarations, 3,890 operations and 142 match
references across 1,629 cases. Three conditional assertions name a
database or collection instead of the runner. They remain visible
in the index with no execution credit. The history manifest was
unchanged. All 239 focused MongoDB steps passed and both reports
replayed. Two manifests agreed and 3,914 offline checks passed.
No Mako run.

**Finish the driver text review and separate entry counts from verdicts**
(`7bc41d989dd68506`, 23,152 histories, 5,437 rules, 2,776 documents).
All [3,857 flagged lines](driver-review.md) in 92 documents now
have a disposition. The 1,038 entries include 319 with scoped cases,
380 partial, 87 open, 35 disputed and 217 about context, design or
other versions. Each document links to its remaining work. The
manifest was unchanged. Eighteen of 21 OIDC examples passed. Two
constructors succeeded without a callback or application request and
one diagnostic did not identify the prohibited setting. The report
replayed, two manifests agreed and 3,914 offline checks passed.
No Mako run.

**Retain the 22 unlinked primary requirements and replay their exact misses**
(`1d832e0cc2d989b5`, 23,152 histories, 5,437 rules, 2,776 documents).
The [ledger](reviews.json) explains the 22 primary rules with no passing
example or decision link at the [last audit](validation/bindings-rules.md#no-passing-check-no-decision-link).
Replays reproduced all 49 distinct missed positions. Nine deployment
suites matched 967 of 996 steps. The library and BSON suites matched
8,175 of 8,324 calls, including 20 misses from this group. Retention
changes neither the public rule nor the verdict. All eleven reports
replayed, two manifests agreed and 3,916 offline checks passed.
No Mako run.

**Separate ordinary cursor delivery from automatic change stream resumption**
(`bf82e49fb2cace41`, 23,170 histories, 5,446 rules, 2,776 documents).
The collection aggregate helper delivered both filtered and unfiltered
changes after an empty batch. MongoDB matched all 235 steps in 31
histories across the two suites. All 16 private cursor programs matched
136 calls, including ordinary failures and watch resumption. The
[driver review](driver-review.md) now has 85 open entries. The two
manifest generations agreed, both live reports and the private
report replayed, and 3,919 offline checks passed. No Mako run.

**Distinguish initial selection failure from an unavailable retry target**
(`f9a58066b52caf56`, 23,192 histories, 5,453 rules, 2,776 documents).
The [driver review](driver-review.md) now distinguishes no initial
command from one send and failed reselection for five operations. The
two private suites matched 55 of 57 calls. Find and aggregate lost the
previous server error and reported selection failure. Both C-specific
predictions matched. Insert, update and delete kept the original code.
The live retry clock controls repeated 64 of 70 steps and six of six
alternate checks. All three reports replayed, two manifests agreed
and 3,922 offline checks passed. No Mako run.

**Check compressor warnings, numeric levels and actual greetings**
(`695fc9480b501449`, 23,223 histories, 5,456 rules, 2,776 documents).
All 19 new URI cases passed. They separate the stored zero from the
integer getter fallback and require an individual warning for each
unknown name. The full settings suite matched 1,606 of 1,611 calls.
Both live suites matched all 110 steps. The separate zlib order example
still differed. All reports replayed, two manifests agreed and 3,923
offline checks passed. The [driver review](driver-review.md) has 81
open entries. No Mako run.

**Prepare both routers before distinct in a transaction**
(`eb1e5b9e1c7bb626`, 23,227 histories, 5,459 rules, 2,776 documents).
On a two-router cluster a separate client sent distinct outside any
transaction to each discovered endpoint. The application then checked
distinct values and committed or aborted on its chosen router. Both
orders passed. The new selection, transaction controls and client
lifetime checks matched 628 of 628 steps in 22 histories. The three
reports replayed, two manifests agreed and 3,924 offline checks passed.
No Mako run.

**Apply inclusive unified numeric bounds to C cursor results**
(`c2aa90b9c83c1078`, 23,237 histories, 5,461 rules, 2,776 documents).
The specification tests `$$lte` and `$$gte` after an exact read,
including the int64 neighbors of the binary64 consecutive integer
limit. The pinned C test utility does not register either operator.
The 36 runner programs matched 218 of 218 MongoDB steps. The report
replayed, two manifests agreed and 3,928 offline checks passed.
No Mako run.

**Measure the server description clocks across disconnect and delayed hello**
(`24311536b53ac933`, 23,261 histories, 5,469 rules, 2,776 documents).
The selection test recommends a zero reset and the monitoring rule
clears RTT. The C getter returned -1. A negative sample other than
that sentinel entered the private C average. Four separate release
predictions matched. The library suite matched 4,293 of 4,433 calls.
The first offline check found four unregistered cleanup positions.
After registering their exact alternative predicates all calls received
verdicts. All 261 live steps passed. Both reports replayed, two
manifests agreed and 3,931 offline checks passed. No Mako run.

**Require selection and monitoring progress with a blocked router**
(`c150231a2098b46d`, 23,265 histories, 5,472 rules, 2,776 documents).
The C selection wait log and two held discovery replies establish
the ordering on a real mongos pair. The pending ping or insert used a
separate connection. The available monitor completed a second check
before the blocked reply was released, in both seed orders. MongoDB
matched 58 of 58 steps. A separate heartbeat clock prediction still
differed. Both reports replayed, two manifests agreed and 3,934
offline checks passed. No Mako run.

**Isolate authentication counters on monitoring and application sockets**
(`76eb7ac365e8e0f3`, 23,269 histories, 5,474 rules, 2,776 documents).
After two confirmed polling heartbeats on a new one-client pool,
server counters had no negotiation, speculative login or SCRAM
attempts. Each dbStats authenticated once. Both suites matched 32
of 32 checks. The [driver review](driver-review.md) has 74 open
entries. Both reports replayed, two manifests agreed and 3,937 offline
checks passed after registering the helper and its native adapter.
No Mako run.

**Link the frozen driver review to scheduled validation evidence**
(`76eb7ac365e8e0f3`, 23,269 histories, 5,474 rules, 2,776 documents).
The [review report](../../../tests/mongodb/contract/driver_evidence.py)
checks the driver text at a specific revision and reconciles its
links with the audited rule counts. Cases, partial entries and open
work stay separate. Repeated references to a rule do not increase
the rule counts. Six targeted checks passed. The reviewed ledger
contains 1,038 entries and links 1,057 distinct rules. No Mako run.

**Separate diagnostic type rejection from successful reply shape**
(`cca57af8040a81cd`, 23,269 histories, 5,478 rules, 2,776 documents).
The diagnostic suite matched 346 of 356 primary steps. Keep all ten
type differences. Each had a matching independent interpretation on
the wire and C paths. For binary collections, dbHash returned both
names. Four binary validate flags gave results consistent with the
enabled controls on clean data. This does not prove that a particular
scan ran. Both independent profiling predictions still differed.
The report replayed, two manifests agreed and 3,940 offline checks
passed. No Mako run.

**Separate exported trace fields, scope and unified span assertions**
(`6ba39918b9598170`, 23,284 histories, 5,493 rules, 2,776 documents).
The supplemental Java observer checked exported find spans. Eleven
of fifteen new histories matched. All three unified payload settings
and all 45 tree comparisons matched. Public fields agreed after both
sides dropped metadata. The unfiltered comparison, metadata omission,
port attribute type and span kind differed. The port value agreed.
These observations include Micrometer and its OpenTelemetry bridge.
They cannot establish a server or libmongoc deviation. The prior
tracing suite matched 63 of 69 steps. Both reports replayed after
copying the started event into a mutable map, two manifests agreed
and 3,948 offline checks passed. No Mako run.

**Locate operation exceptions and protect sensitive trace fields**
(`8b6546535a11d642`, 23,293 histories, 5,502 rules, 2,776 documents).
The supplemental observer found separate command and operation
exceptions on network and server failures. A successful retry
carried no error and a sensitive update left no command span or
private marker. Five of nine error trials differed on error type.
The three tracing suites matched 78 of 93 steps in total. All three
reports replayed, two manifests agreed and 3,952 offline checks
passed. No Mako run.

**Check cursor lifetime and identity on exported spans**
(`7740b488348cfb8b`, 23,303 histories, 5,512 rules, 2,776 documents).
With two continuations the Java observer saw the sent id on
both getMore commands. A separate early close omitted the id on
killCursors. Eight cursor predictions differed on scope, finish time,
identifiers or type. This includes the failed getMore before cleanup.
The four tracing suites matched 80 of 103 steps. All reports replayed,
two manifests agreed and 3,956 offline checks passed. No Mako run.

**Measure catalog cursor budgets and cleanup after expiry**
(`9e9bd1922cb68422`, 23,321 histories, 5,530 rules, 2,776 documents).
The Node observer matched all 18 index and collection cursor checks.
Iteration, lifetime and buffered results differed as predicted. A
600 ms delayed kill failed after 206 to 211 ms on refreshed budgets
and succeeded after 606 to 678 ms with explicit 1500 ms overrides.
The existing tailable suite matched 101 of 105 steps. Three ordinary
collection alternatives matched. The capped router trial timed out
on the first getMore, one earlier than the prior audit. Both reports
replayed, two manifests agreed and 3,960 offline checks passed.
No Mako run.

**Measure retry budgets and separate zero from an absent timeout**
(`f7233f50d9007824`, 23,343 histories, 5,556 rules, 2,776 documents).
The 22 PyMongo trials matched 18 primary predictions. Two code 89
failures preceded success on the third read under a decreasing
budget. The unset controls stopped after two. The four differences
in database enumeration with timeoutMS zero matched the independent
socket timeout controls, including both retry settings. All 18
catalog cursor trials matched. Both reports replayed, two manifests
agreed and 3,964 offline checks passed. No Mako run.

**Check timeout inheritance at four scopes and output aggregation modes**
(`c6bf3e7d0a30b60b`, 23,363 histories, 5,577 rules, 2,777 documents).
The Node observer matched 16 of 20 option trials. Three negative
limits below the client were accepted. The large limit propagated
above 2147483647. The server returned code 2, matching the independent
[8.0 release test](https://github.com/mongodb/mongo/blob/r8.0.38/jstests/noPassthrough/max_time_ms.js#L258-L289).
Node also warned of timer overflow. A separate pilot timed out before
the error arrived. Both aggregation stages rejected iteration and
stored the expected document under lifetime mode. All 18 catalog
checks passed. Both reports replayed, two manifests agreed and 3,968
offline checks passed. No Mako run.

**Separate the maxTimeMS numeric type from its release ceiling**
(`efdd681a407d695c`, 23,367 histories, 5,584 rules, 2,777 documents).
MongoDB 8.0.38 matched all 116 steps in the raw and C ping and find
schedules. Both accepted 2,147,483,647 and rejected the next integer.
The wider interpretation from the declarations matched none of the 36
independent comparisons. The [release tests](https://github.com/mongodb/mongo/blob/r8.0.38/jstests/noPassthrough/max_time_ms.js#L258-L289)
supply the ceiling. The type checks now preserve exact Decimal128 bounds.
The report replayed, two manifests agreed and 3,973 offline checks passed.
No Mako run.

**Check the indexed donor task before changing the orphan retention delay**
(`6a4ae9bebf98605e`, 23,367 histories, 5,587 rules, 2,777 documents).
After a timeout in the full audit, the old partition suite passed
708 of 708 steps on a separate repeat. The revised schedule observes
the two orphans in the negative range and checks their task identity
across a one-second cleanup timeout. Only then does the test raise the
retention parameter. The task disappears before the longer delay.
All 715 partition and 445 automatic migration steps passed. These
observations do not establish the cause of the earlier timeout.
Both reports replayed, two manifests agreed and 3,974 offline checks
passed. No Mako run.

**Test the lifetime of a session budget across a transaction**
(`64c927b7ea8b1e3d`, 23,388 histories, 5,608 rules, 2,777 documents).
Node matched 18 of 21 session schedules. After a 400 ms pause the three
updates spent the remaining client, session or callback budget. The
three findOne operations used 7,599 to 7,600 ms, the original client
limit. The respective commit budgets were 7,190, 5,090 and 2,990 ms.
All six explicit read overrides failed before dispatch. The abort
budget was refreshed and the separate client found no committed row.
The report replayed, 564 of 567 steps passed including setup, both
manifests agreed and 3,978 offline checks passed. No Mako run.

**Bound retryable reads and writes by one operation deadline**
(`62b1681ba67cb12b`, 23,401 histories, 5,621 rules, 2,777 documents).
All 13 PyMongo trials matched. With a 500 ms deadline each operation
reached a fifth attempt after four delayed transient errors. The last
wire budgets were 57 and 58 ms and both operations timed out. The
untimed controls stopped after two attempts. Separate trials covered
zero, disabled retries, duplicate key and non-retryable failures.
All 351 steps including setup passed. The 22 prior read cases repeated
the four socket-limit differences with four matching controls. Both
reports replayed, two manifests agreed and 3,981 offline checks passed.
No Mako run.

**Observe checkout timeouts and queue order under contention**
(`274bffe91cc80142`, 23,410 histories, 5,631 rules, 2,777 documents).
PyMongo matched eight of nine schedules. With five queued callers,
surviving waiters reused the connection in arrival order. A 600 ms
budget with 370 ms already spent allowed 230 ms for checkout. A
2,100 ms budget survived a 531 ms wait and sent 1,568 ms on find.
With an explicit zero the waiter expired at 180 ms, matching the
separate unset control. The report replayed, both manifests agreed
and 3,985 offline checks passed. No Mako run.

**Check pending connection limits and the order of pool shutdown**
(`6a24f2c0630cd93c`, 23,420 histories, 5,641 rules, 2,777 documents).
PyMongo matched eight of ten pool schedules. Five simultaneous
readers reached the configured establishment limit in each trial.
The idle and held connections closed in the expected order relative
to pool closure. In both traced cases Python entered socket.close
before delivering its connection-closed event. The public pseudocode
puts those actions in the opposite order. The internal flag is not
observable. The report replayed, two manifests agreed and 3,989
offline checks passed. No Mako run.

**Trace interrupted steps to frozen rules and shorten cleanup checks**
(`6a24f2c0630cd93c`, 23,420 histories, 5,641 rules, 2,777 documents).
The deletion-tasks selection reuses the three short-delay schedules.
It passed 287 steps in 29.172 seconds, 3 minutes 10 seconds including
preparation and 3,991 offline checks. The previous two wider selections
took 23 minutes 28 seconds including the default-delay observation.
The main suite still contains the default-delay test.
The report readers verify the digest of a [frozen history](validation/histories/4bb6dc09979ce4f548c4918c012058d79ea64ad7dc7eb86148c7411f3387d174.json)
before recovering its unexecuted obligations. Those positions remain
without credit. The focused report replayed. No Mako run.

**Exercise repeated logical session disposal without reusing a destroyed C handle**
(`30eeca919f30bee9`, 23,434 histories, 5,655 rules, 2,777 documents).
All 14 Node and PyMongo cases passed, including an injected abort
error on first disposal. Sessions ended three times, rejected both
later operations and allowed two replacements with distinct session
identities. A different client verified the final documents. The
C destructor frees its handle and is not a repeatable operation.
All 378 steps including setup passed, the report replayed, both
manifests agreed and 3,994 offline checks passed. No Mako run.

**Separate client deadlines from heartbeats and round-trip measurements**
(`d12dc68aa0d62da3`, 23,442 histories, 5,663 rules, 2,777 documents).
All eight PyMongo cases passed. The relay delayed intact polling,
streaming and round-trip measurement replies for 460 ms. Monitoring
continued on the same connections even with a 220 ms client limit.
The application find carried a positive budget in each limited case.
The streaming monitor and its round-trip monitor used separate
connections. The report replayed, two manifests agreed and 3,997
offline checks passed. No Mako run.

**Track a deadline across construction, writing and segmented reads**
(`8bff9f686a8382df`, 23,448 histories, 5,669 rules, 2,777 documents).
Four of six PyMongo cases matched. Under a 285 ms deadline the
segmented reply timed out after two completed socket reads. The
longer and unset controls received the whole reply. With a 460 ms
encoding delay the request was sent after the deadline. With the
same pause on return from writing, two zero-timeout reads completed
and the API returned the available reply. Both discrepancies remain.
The report replayed, two manifests agreed and 4,001 offline checks
passed. No Mako run.

**Separate missing search indexes from command monitoring**
(`9ab22a7938fe4d75`, 23,464 histories, 5,687 rules, 2,777 documents).
Node and PyMongo both omitted default concerns, sent the named
and unfiltered list stages and suppressed both missing drops. Both
independent checks passed. Of 16 primary checks, 15 passed. PyMongo
reported two succeeded events for replies with `ok: 0` and code 26.
Node reported two failed events. These controlled Community errors
establish no positive search service behavior. The report replayed,
two manifests agreed and 4,005 offline checks passed. No Mako run.

**Compare structured pool logs with the prescribed connection fields**
(`418e5df39a3017fe`, 23,476 histories, 5,701 rules, 2,777 documents).
PyMongo matched six of twelve primary checks. On idle and stale
closure both independent lifecycle checks passed, with different
reason strings. The constructor rejected a zero idle or wait limit
alone and the joint zero case. A zero maximum size was logged, a
zero minimum was omitted. The timed checkout, handshake, shutdown,
network error, explicit settings and level checks retain their own
evidence. The report replayed, two manifests agreed and 4,011 offline
checks passed. No Mako run.

**Execute the published pool schedules on a private MongoDB endpoint**
(`7e0e39839d35c326`, 23,509 histories, 5,738 rules, 2,810 documents).
The 26 unit and seven integration schedules describe 212 operations
and 168 ordered events. PyMongo matched 30 of 33 primary predicates
and four of four independent checks. Two timeout strings added the
pool size and wait limit. On a failed background handshake, the
connection closed before server discovery cleared the pool. This
matches the procedural reading and conflicts with the event array.
Only the 26 unit schedules shared a process. The 33 scenarios took
25.367 seconds. The report replayed, two manifests agreed and 4,017
offline checks passed. No Mako run.

**Distinguish the client host callback from the default domain and suffix checks**
(`c97009408e85bf1f`, 23,527 histories, 5,756 rules, 2,810 documents).
All 18 PyMongo cases passed. An isolated resolver supplied reserved
names, mapped only the declared targets to a private server and
recorded connection attempts, heartbeats and pings. The callback
received normalized names. A raised exception kept its original
cause. Conflicting settings, non-boolean results and mixed rejected
answers never reached an endpoint. The shared server run took
1.855 seconds. The report replayed, two manifests agreed and 4,022
offline checks passed. No Mako run.

**Verify SRV callback rescans and the router reported on a retry error**
(`16fcd8b9706badfd`, 23,542 histories, 5,771 rules, 2,810 documents).
All six DNS polling programs and nine Java retry programs matched.
The three private routers served two real DNS periods. The first
28-step run matched live but replay compared JSON key order. After
fixing the trace check and restarting an interrupted verification
on the combined snapshot, all 28 polling steps and 207 retry steps
including repeated setup passed and replayed. The initial SRV
checks passed 18/18. The same three CMAP differences remain, with
30/33 primary and 4/4 independent matches. Four private C suites
matched 1,160 of 1,323 programs. The five remaining unlinked rules
without a pass in the interface audit now have decisions preserving
the 15 C differences. All eight reports replayed, both manifests
agreed and 4,032 offline checks passed. No Mako run.

**Compare selection and checkout waiters and exercise connection rate limits**
(`218e48280bcb0707`, 23,547 histories, 5,776 rules, 2,810 documents).
One, four and twelve readers waited at both selection and checkout.
This bounds equal admission through twelve. The exact ceiling remains
open. With 100 readers and the published rate limit, 217 plaintext
and 218 TLS checkouts failed. Neither pool cleared. A pilot incorrectly
limited the count to two attempts per worker. The specification has
only a lower bound of ten. The final test checks individual failure
reasons and reconciles every checkout start. Both reports passed
live and on replay, two manifests agreed and 4,039 offline checks
passed. No Mako run.

**Measure foreground rescan timing and connection reuse after a failed heartbeat**
(`91d07cfc047380da`, 23,556 histories, 5,786 rules, 2,810 documents).
All 26 cooldown steps including router setup passed. Continuous
selection reconnected after 5.002 seconds. The second router
remained eligible while the first cooled down. Four of five
authenticated checks passed. The two overload variants kept the
connection and used one login. The ordinary command error did too,
contrary to the general monitoring procedure and in agreement with
the independent C scanner prediction. A forced disconnect required
a new connection and a second login. Both reports replayed, two
manifests agreed and 4,048 offline checks passed. No Mako run.

**Measure typed backoff overrides and retry only the bulk result page**
(`02a86f4988c41d9a`, 23,572 histories, 5,802 rules, 2,810 documents).
All 16 new programs passed. An integer base of 50 produced 100 and
200 ms gaps with jitter fixed at one. The unchanged baseline and
noninteger, zero or negative bases produced 200 and 400 ms gaps.
The relay added the field to real 8.0 errors. The 9.0 server
parameter remains outside this profile. All page retries kept the
session and cursor. On terminal errors the client killed the cursor
and retained both insert counts with one verbose ID. Three regression
suites also passed for 146/146 steps across four replayed reports.
Two manifests agreed and 4,054 offline checks passed. No Mako run.

**Verify write labels before dispatch and the identity of both TLS services**
(`d805ffc0e2a8ee9c`, 23,581 histories, 5,813 rules, 2,810 documents).
All 162 write steps including setup passed. Handshake errors
carried both backpressure labels. A writer waiting behind a
failed reader saw the pool pause. Both failures carried the write
label when retries were enabled. The two exact CMAP diagnostics
differed. The binding reported a paused pool without the published
cause prefix. Nine TLS steps passed across two private routers with
the same client-facing name. Wrong identities failed verification
before hello. Both reports replayed, two manifests agreed and
4,061 offline checks passed. No Mako run.

**Check unsupported reply sections and waiting for pool readiness**
(`bdcdf1b59540b848`, 23,589 histories, 5,821 rules, 2,810 documents).
All three C reply checks passed. An unknown section type before
or after the body closed the socket before the next ping. The
unchanged control reused its connection. All 27 pool preparation
steps including setup passed. The runner waited for two ready
connections per pool, timed out on blocked creation and skipped
the wait when omitted or unnecessary. Both reports replayed,
two manifests agreed and 4,070 offline checks passed. No Mako run.

**Verify credential snapshots and session ownership across clients**
(`5446910968cf5e27`, 23,592 histories, 5,824 rules, 2,810 documents).
All three identity cases, 28 negotiation cases and four monitor
authentication cases passed. Changing the original URI left the
first client's identity intact. A foreign session option
was rejected before sending a command. Multiple credentials
on one client have policy tests only. All three reports replayed,
two manifests agreed and 4,074 offline checks passed. No Mako run.

**Measure status requests across two TLS clients**
(`9fdcc52fe4c0ff0d`, 23,596 histories, 5,828 rules, 2,810 documents).
All four path cases passed. Both C clients observed a single
lookup for a good or revoked leaf and two for unknown status.
No requests reached either intermediate endpoint. The model
checks all four identifier fields, time bounds and replacement.
The 72 existing certificate cases passed. Both reports replayed,
two manifests agreed and 4,079 offline checks passed. No Mako run.

**Check signed certificate status and repeated authentication**
(`f28781331ba840e9`, 23,605 histories, 5,837 rules, 2,810 documents).
All 116 steps passed across six suites. On the local TLS listener,
a current status allowed a greeting and ping. A sibling certificate,
expired interval or future start stopped dispatch. Three independent
C clients authenticated in each of five SCRAM schedules, including
mechanism changes and password updates. The model covers cache
keys and value shapes. The fixture cannot observe private cache
hits. All six reports replayed, two manifests agreed and 4,086
offline checks passed. No Mako run.

**Check OIDC file selection and reauthentication**
(`761f1119fef5763a`, 23,610 histories, 5,844 rules, 2,810 documents).
The two individual Kubernetes file cases and the updated file
after error 391 matched the published rules. With both variables
present, the C driver selected AWS before Azure. Its test provider
returned no credential. Both independent C predictions matched.
All 163 other OIDC protocol steps passed. The peer received local
labels only. No external provider was contacted. Both reports
replayed, two manifests agreed and 4,090 offline checks passed.
No Mako run.

**Check local OIDC provider requests and failure diagnostics**
(`1f8b8084353eab9e`, 23,619 histories, 5,857 rules, 2,810 documents).
The Python binding matched eight of nine provider cases. It
selected the AWS file with both inputs present. Four provider
errors stopped before authentication but omitted the fixture
response body. The C file controls matched three of five, with
both C alternatives confirmed. The human flow matched 18 of 21.
All three reports replayed, two manifests agreed and 4,094
offline checks passed. Only mock provider data was used.
No Mako run.

**Isolate process-wide observer changes and overlap independent clients**
(`1f8b8084353eab9e`, 23,619 histories, 5,857 rules, 2,810 documents).
The combined driver helper run finished all 5,129 steps in
1,018 seconds. All SRV rescans passed and no deployment was
blocked. Of 97 differences, two involved proxies. All 186 proxy
steps passed in isolation. Both runs of the foreground command
case matched the C interpretation. All three reports replayed.
Two manifests agreed and 4,098 offline checks passed. No Mako run.

**Separate version restrictions on key rewrapping**
(`238e8418fea55149`, 23,619 histories, 5,858 rules, 2,810 documents).
The historical method error applies to libmongocrypt 1.5.0 and
1.5.1. The pinned C driver requires at least 1.21.0 for the
feature. Check both version policies offline and read the loaded
version at a successful rewrap. All 2,215 key vault steps passed
with 1.21.3 in 132 seconds. The report replayed, two manifests
agreed and 4,100 offline checks passed. No Mako run.

**Check ordered write sizes before automatic encryption**
(`c0a9ee86298a2728`, 23,635 histories, 5,865 rules, 2,811 documents).
For the plain local schema, the collection API stored a single
2,100,000 byte field. Client bulkWrite refused it before analysis,
matching the separate C size check. Both APIs split larger pairs
and preserved all rows. The two independent schema warning checks
differed. Library diagnostics did not count. The key vault report
replayed with 2,294 of 2,295 primary steps passing. Two manifests
agreed and 4,108 offline checks passed. No Mako run.

**Observe auxiliary analysis process arguments and selection**
(`e1677bb89980552d`, 23,647 histories, 5,872 rules, 2,811 documents).
All twelve new C programs matched the typed contract. The driver
refused a numeric argument shown in the prose. After a dropped
greeting, the next connection arrived in 501 ms. Persistent
failure produced two starts with spawning enabled and none with
it disabled. A local observer reported the arguments and stream
redirection. The key vault report replayed with the existing
single bulk difference. Two manifests agreed and 4,114 offline
checks passed. No Mako run.

**Distinguish C KMS option checks from TLS requirements**
(`f1d26fb617583f2e`, 23,673 histories, 5,877 rules, 2,811 documents).
Both encryption constructors rejected attempts to disable TLS.
Across four cases the C implementation returned its general
insecure-option message instead of the specific required message.
All four separate C predictions matched. The 22 other constructor
cases passed, including named providers. The key vault report
replayed with 2,480 of 2,485 steps passing. Two manifests agreed
and 4,118 offline checks passed. No Mako run.

**Check KMS identity through local and nested TLS**
(`08244ec525a5b7cc`, 23,688 histories, 5,882 rules, 2,811 documents).
All 15 KMIP observations passed across direct loopback, HTTP and
HTTPS CONNECT. The driver authenticated the service independently
of the proxy. A bad name, an unrelated CA and a missing client
certificate stopped application traffic. The peer never supplied
a key. All vault reads were empty. The report replayed with the
five previous differences. Two manifests agreed and 4,121 offline
checks passed. No Mako run.

**Check AWS exchange shapes and environment selection**
(`e3fdea303cdd9e2f`, 23,707 histories, 5,891 rules, 2,811 documents).
Of 19 C cases, 18 matched the published requirements, including
nonce length and prefix checks, host limits and token presence.
The C client selected the URI inputs before environment values.
The separate C prediction matched. Only the fixed application read
reached MongoDB. These observations use synthetic labels and make no
claim about AWS service acceptance. The report replayed, both
manifests agreed and 4,126 offline checks passed. No Mako run.

**Check environment refresh after creating a second client**
(`49a3fa3878962c87`, 23,710 histories, 5,894 rules, 2,811 documents).
All three same-process C checks matched for adding a session token,
removing it and authorizing after a rejection. All used local inputs
and a private peer. Dynamic endpoint caches still have model evidence
only. The other 19 cases reproduced the URI precedence difference
with a matching independent C prediction. Both reports replayed,
both manifests agreed and 4,131 offline checks passed. No Mako run.

**Keep legacy and unified test credential maps distinct**
(`b200c6402cc206c8`, 23,727 histories, 5,899 rules, 2,811 documents).
All 17 new local constructor cases passed. Empty legacy maps take
static inputs, while unified maps preserve missing fields, empty
providers and explicit values. Both constructors refused named
on-demand credentials. The vault report retained five differences
and replayed. The two manifests agreed and 4,136 offline checks
passed. There was no remote key operation and no Mako run.

**Overlap isolated encryption fixtures**
(`b200c6402cc206c8`, 23,727 histories, 5,899 rules, 2,811 documents).
Keep each setup and program together. The 153 vault fixtures took
55.162 seconds with six workers and 325.855 seconds serially on
this contract. Both reports had the same five differences, order
and independent verdicts. The observed retry delay and the number
of connection attempts to an unavailable service varied within
their bounds. All 8,266 primary queryable steps passed in 164.051
seconds. Four independent predictions differed as before. Both
reports replayed and 4,138 offline checks passed. No Mako run.

**Account for the original unified test environment**
(`5626eeb720c13434`, 23,727 histories, 5,899 rules, 2,811 documents).
The [environment audit](environments.md) traces all 1,629 cases.
No Serverless-only condition remains. The original notice retires
that test plan. The 39 local CSFLE histories cover 147 assertions
without certifying the upstream environment. Another 375 controls
give no credit to the 1,616 gated sites. Both manifests agreed and
4,144 offline checks passed. Both focused reports replayed, with
294 passing OIDC and required API steps. No Mako run.

**Exercise all seven SFP client configurations over a private TLS relay**
(`95089d07a6bf2738`, 23,734 histories, 5,905 rules, 2,811 documents).
All seven local configurations passed. Check authentication, commands,
server API, zlib and cleanup. The hosted Atlas environment remains
conditional. The separate balanced pool suite reproduced three
differences. Both manifests agreed, both reports replayed and
4,148 offline checks passed. All 1,038 driver review groups now
have a disposition, including 414 partial and 38 disputed. No Mako run.

**Review all 31 newly unlinked rules without a passing check**
(`467f78dd049e420d`, 23,734 histories, 5,905 rules, 2,811 documents).
The [review](completion.md#community-draft-review) preserves all
31 original outcomes. Four focused Java trace selections collected
51 bounded observations. Each report replayed with all 23 expected
differences still visible. The two manifests agreed and 4,153
offline checks passed. No Mako run.

**Test both sides of the sampling cutoff and the fractional argument**
(`e9760ba84c8adc9d`, 23,746 histories, 5,910 rules, 2,811 documents).
The three [sampling selections](mongo80/sample_plans.py) matched
595 of 603 steps. The six explanations at exactly five percent
selected a random cursor. These satisfy the separate inclusive
hypothesis and fail the strict reading. Both fractional commands
succeeded despite the integer rule. All three reports replayed,
the two manifests agreed and 4,159 offline checks passed. No Mako run.

**Check typed comments in both log rotation modes**
(`b1e454e9907f43f4`, 23,776 histories, 5,912 rules, 2,811 documents).
All 200 raw and C [typed comment checks](interface.md#bson-comments-during-file-rotation)
and the 48 prior diagnostic steps passed. Four missing default comments
and the binary rejection disagreement remain. Only the four string
controls in the new raw matrix can count toward the manual string
row. All four selections replayed, the two manifests agreed and
4,161 offline checks passed. No Mako run.

**Follow cursor namespace changes and watch recovery errors**
(`a00773736b74cd39`, 23,790 histories, 5,917 rules, 2,811 documents).
All 30 [private C programs](interface.md#reply-namespaces-and-change-stream-recovery)
passed their 254 calls. Fourteen new cases test changed namespaces,
missing resume tokens and recovery after failed cleanup. The live
aggregate stream controls passed all 30 steps. Both reports replayed,
the two manifests agreed and 4,164 offline checks passed. The driver
review now has 372 case groups and 411 partial groups. No Mako run.

**Keep bulk write page and cleanup errors distinct**
(`319f83055d51093b`, 23,794 histories, 5,919 rules, 2,811 documents).
The [C cleanup programs](interface.md#client-bulk-error-programs)
matched all four cases. Together with earlier controls, seven
private calls and 27 live MongoDB steps passed. All three reports
replayed, the two manifests agreed and 4,167 offline checks passed.
The 373 driver case groups describe the exercised portions only.
410 groups remain partial and 38 disputed. No Mako run.

**Keep Kubernetes file precedence separate from provider success**
(`730a482d6806971c`, 23,796 histories, 5,921 rules, 2,811 documents).
Both single-file PyMongo controls selected the expected label. With
both files available the read succeeded but the driver selected the
AWS label. The [source decision](reviews.json) keeps the Azure-first
requirement. The [frozen rule index](validation/reviewed-rules.md)
retains its failed comparison. Ten of eleven steps matched and all
four separate diagnostics differed. The focused report replayed,
both manifests agreed and 4,171 offline checks passed. The private
files contain fixture labels only. No Mako run.

**Separate session and deployment clocks**
(`abb7b027b8277e75`, 23,802 histories, 5,923 rules, 2,811 documents).
The [two-session peer](interface.md#logical-clock-forwarding)
matched all 108 calls in six C programs. Five existing retirement
programs matched 35 calls. The replica and router checks matched
all 44 live steps. The independent heartbeat prediction still
differed. Four reports replayed, the manifests agreed and 4,173
offline tests passed. The review now has 375 case groups, 408
partial and 38 disputed. No Mako run.

**Check watch conflicts and BSON comments across scopes**
(`68262001dde20a9e`, 23,889 histories, 5,927 rules, 2,811 documents).
The [position and comment cases](interface.md#competing-positions-and-watch-comments)
cover collection, database and deployment watches. The two live
selections matched all 1,588 steps in 123 histories, including
21 conflict and 66 comment programs. Both reports replayed, the
manifests agreed and 4,176 offline tests passed. The driver review
has 377 case groups, 406 partial and 38 disputed. No Mako run.

Open. Every declaration, option, operator and operational capability needs
evidence and a disposition. Retired comparisons and internal test commands
cannot fill these gaps.
