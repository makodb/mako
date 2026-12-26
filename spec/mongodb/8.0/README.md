# MongoDB 8.0 interface contract

**[Core V1](v1/README.md) is published.** Its [reference audit](validation/core-v1/README.md)
passed all 142 behaviors across 32 command names on MongoDB Community
8.0.38 and libmongoc 2.6.1. See the [release checklist](completion.md#v1-release-checks)
and [roadmap](../../../docs/architecture/mongodb-8-roadmap.md) for the
scope and remaining profiles. GridFS stays optional. The Mako deployment
commands below apply to a later implementation phase.

The [latest full reference audit](validation/README.md#latest-full-audit)
measures the broader contract. See the [remaining limits](interface.md#domain-and-obligations-still-open).
Focused results on later revisions appear in the [progress log](progress.md).

The [source review checkpoint](validation/reviewed-checkpoint.md)
at `fa08d58a93` covers 5,905 rules. Of these 5,309 passed
everywhere scheduled, 288 at some sites and 308 at none.
The [breakdown](validation/reviewed-split.md) explains how competing
predictions affect the count. The [exception review](validation/reviewed-exceptions.md)
links each first difference without a matching alternative to its
source. Read the [audit](validation/README.md#source-review-audit)
for deployment limits and [timings](timing.md#december-26-parallel-audit)
for the cost of focused and complete runs.

The [monitor checkpoint](validation/monitors-checkpoint.md) at
`b1e42006ed` counts 5,771 rules. Of these 5,188 passed everywhere
scheduled, 289 passed at some sites and 294 at none. The
[audit](validation/README.md#monitors-and-credential-lifetimes)
retains the original and repeated selection. See the [rule index](validation/monitors-rules.md)
and [driver evidence](validation/monitors-driver.md) for limitations.

The [interface checkpoint](validation/interfaces-checkpoint.md)
at `debb88f6ab` covers 5,474 written rules. Of these 4,920 passed
at every scheduled site, 305 at some and 249 at none. The [rule
index](validation/interfaces-rules.md) traces each gap. The [driver
review](validation/interfaces-driver.md) distinguishes requirements
from evidence. The [audit](validation/README.md#interface-and-driver-review)
preserves 41 unchecked positions alongside a separate successful repeat.

The [argument and option checkpoint](validation/bindings-checkpoint.md)
at `076f0d98e9` covers 5,324 rules. Of these 4,809 passed at every
scheduled site, 285 at some and 230 at none. All MongoDB steps have
verdicts. One deployment failed to stop cleanly. The [rule index](validation/bindings-rules.md)
lists every missed rule. The [comparison](validation/bindings-changes.md)
distinguishes new issues from recurring differences.

The earlier [discovery checkpoint](validation/discovery-checkpoint.md) at
`7d8cd2afcc` covers 5,197 rules. Of these 4,700 passed at every
scheduled site, 276 at some and 221 at none. Every MongoDB step
has a verdict. The [43 topics](validation/discovery-checkpoint.md#topics-without-a-matching-second-prediction-on-the-first-difference)
identify the 132 first differences without a matching alternate
prediction. [Other differences](validation/discovery-findings.md)
and [gated assertions](validation/discovery-assertions.json) remain
open. See [each rule without full evidence](validation/discovery-rules.md)
for a missed example and any linked decision. The
[follow-up review](validation/discovery-review.md) separates 11
deployment rules, four private C rules and 17 supplemental driver
checks that had no passing example or decision link. No command is
certified complete.

This directory is the boundary between published MongoDB behavior and
the Mako implementation. See the [roadmap](../../../docs/architecture/mongodb-8-roadmap.md)
for milestones, scope and the rule for handling disagreements.

Read the [formal semantics](interface.md), [clause registry](rules.json)
and [executable histories](mongo80/histories.py) together. The default
check verifies their consistency and runs rejecting examples. Use
`coverage --details` for rule witnesses and uncovered commands. See the
[profile matrix](coverage.md) for a snapshot. Coverage
reports describe the model independently of any endpoint verdict.

For the 23 numbered [CRUD tests](interface.md#numbered-crud-prose-tests),
consult the [source and executable links](inventory/crud_prose.jsonl).
Run both the ordinary and fault selections to exercise their distinct
requirements. The index records C interface limitations and removals.

For [CRUD arguments](interface.md#matched-crud-arguments), run
`run mongodb --suite crud-arguments`. Rebuild the paired results with
`crud-report --report REPORT.json --revision COMMIT` on the same
checkout. Supply the full source commit for the individual history
links. The [declarations](coverage.md#crud-driver-signatures) also
list fields unavailable on 8.0 and the exclusion specific to count.
See the [verified pair results](validation/crud-arguments.md) for
individual source links and the three separate disagreements.

The [retry index](inventory/retry_prose.jsonl) links the eight read
and ten write scenarios to C test registrations and the five
[focused selections](interface.md#numbered-retry-prose-tests).
Check the [instrumented runs](validation/README.md#retry-selection-and-backoff)
for branches that command monitoring alone cannot identify.

The [transaction index](inventory/transaction_prose.jsonl) maps ten
test cases to 14 distinct histories. The [transaction prose tests](interface.md#transaction-prose-tests)
list the seven selections, C test fixtures and supplemental drivers.

The [session index](inventory/session_prose.jsonl) maps 23 numbered
entries and 33 C helper registrations. See [session prose tests](interface.md#numbered-session-prose-tests)
for the 99 executable histories, conditional exclusions and controlled
handshake cases. Run them with `--suite session-prose`.

For the [change stream tests](interface.md#numbered-change-stream-prose-tests),
the [topology index](inventory/stream_prose.jsonl) maps 13 active
requirements to 25 applicable replica and router cases. Run the
ordinary selection and both fault selections.

The separate [prerequisite contracts](prerequisites.md) specify cases
which need an environment unavailable to the current audit. They have
their own canonical export, evidence, rejected examples and digest.
They contribute no live verdict or ordinary history coverage.

The [boundary audit](validation/README.md#boundary-and-driver-controls)
at `58faffa59b` records 113,739/114,204 MongoDB steps in the initial
selection and 113,740 with the latest pool repeat. The [comparison
index](validation/boundaries-findings.md) groups failures by topic,
including failed positions without another prediction. The [repeat
record](validation/boundaries-repeats.json) retains the original
observation. The [option evidence](validation/boundaries-coverage.md)
and [progress log](progress.md) identify the relevant revisions.

The [option audit](validation/README.md#isolated-option-controls)
at `88f61e67f` records 95,006/95,147 MongoDB steps and 629/683
private C programs passing. The [comparison index](validation/option-findings.md)
links 41 failure topics and 116 independent public rules to
the frozen clauses. The [option table](validation/option-coverage.md)
counts distinct paths and shows missed pairs. The
[assertion lookup](validation/README.md#reading-published-assertion-evidence)
identifies the nine differing C driver assertions and the prerequisites
for 2,400 gated sites. Check the digest before applying a verdict to a
later history.

Use `--suite strict-read-fields` to check [strict API field boundaries](interface.md#strict-api-field-boundaries)
on the wire and with a versioned C client.
Use `--suite strict-write-fields` to check [strict API write fields](interface.md#strict-api-write-fields)
with inline documents and named OP_MSG sequences.
Use `--suite strict-catalog-fields` for [strict API catalog fields](interface.md#strict-api-catalog-fields)
and the state of collections and indexes after each operation.
Use `--suite strict-encrypted-fields` for [strict API encrypted fields](interface.md#strict-api-encrypted-fields)
and the priority of a missing required array.
Use `--suite strict-cursor-fields` for [strict API cursor fields](interface.md#strict-api-cursor-fields)
and reuse of the original cursor after a rejected continuation.
Use `--suite cursor-field-controls` for [matched cursor settings and exhaustion](interface.md#matched-cursor-settings-and-exhaustion)
with and without replication metadata.

The reference audit joins the five strict field selections to the main raw and
C histories. [Strict field evidence](../../../tests/mongodb/contract/strict_report.py)
reconstructs the expected witness positions using the pinned release
declarations and manifest. It verifies the recorded results against the
failed positions of a complete audit. Supply a commit hash and the
audit file in the two variables below.

```sh
python3 tests/mongodb/contract/strict_report.py --revision "$commit" "$file"
```

The [validation checkpoint](../../../tests/mongodb/contract/checkpoint_report.py)
summarizes one full reference run. Use it to track partial rule
evidence, the first difference in each scheduled history and options
whose controls still lack passing evidence. The report keeps later
failures and disagreements between sources separate. It does not
execute any commands on a database.

```sh
python3 tests/mongodb/contract/checkpoint_report.py --revision "$commit" "$file"
```

[Command outcomes](../../../tests/mongodb/contract/command_report.py)
joins every command page to its scope, raw outcomes and mandatory C
command events. A passing error check counts as error evidence. A
passing event can be redacted or belong to a failed server command.
Clean process exits have a separate column. The report excludes
optional events and counts a position only if every scheduled copy
passed. Use the same audit and immutable commit for each query.

```sh
python3 tests/mongodb/contract/command_report.py --revision "$commit" "$file"
python3 tests/mongodb/contract/command_report.py --revision "$commit" --command find "$file"
```

Use `--json` for all positions recorded as examples. For audits
with event positions, each C example includes the one-based event
index within its call. On the matching trusted checkout
`--verify-plans` rebuilds each projection and checks the compiled
program hashes. The default reads historical files as data.

[Stable request evidence](../../../tests/mongodb/contract/stable_report.py)
uses a separate positive measure. It joins 232 stable command field
declarations and 20 shared arguments to explicit strict requests with
a positive reply. Inline requests, named sequences and required C
command-started events are separate. The same spelling in update
and delete operations of a bulk write has two declarations. A generic
argument overlapping a command field receives no credit on that
command. This measure does not certify the effect of an accepted
option. Use the histories to see the postconditions.

```sh
python3 tests/mongodb/contract/stable_report.py --revision "$commit" "$file"
```

Use `--json` for all selected steps and `--verify-plans` on the
matching local checkout to recompile the programs, check manifest
hashes and compare all projected sites. Default verification reads
the pinned declarations and reconciles the stored sites against the
complete audit without executing historical specifications.

The [restriction audit](../../../tests/mongodb/contract/stable_restrictions.py)
checks that every stable declaration has either a strict acceptance
trial or a specific reason for lacking one. It distinguishes 15
descendants of excluded fields, the required encrypted array, an
internal temporary option, two child session fields during termination
and the prepared commit timestamp. Rejections earn no acceptance
credit. The report separates the trial, omission control and entire
history verdicts. The unversioned prepared transaction is identified
separately.

There are 90 first unstable paths among 141 unstable declarations.
Of the 90, 87 admit a trial with one unstable branch. A required
descendant can still affect the outcome. Three state names require
another unstable branch. A rejection at the parent gives no separate
evidence for the 51 descendants. The inventory covers the versioned
command declarations in this release. Generic arguments are counted
once, separately from command fields. Stable and internal counts do
not imply acceptance or rejection of those fields.

Use `--suite stable-read-options` for [stable read and listing options](interface.md#stable-read-and-listing-options)
under strict version one, including the output collection checks.
Use `--suite stable-write-options` for [stable write options](interface.md#stable-write-options)
and operation-specific bulk variants.
Use `--suite stable-catalog-options` for [stable catalog options](interface.md#stable-catalog-options)
and their effects on validation, views and inherited index collation.
Use `--suite stable-index-options` for [stable index changes](interface.md#stable-index-changes)
and numeric and named commit quorums.
Use `--suite stable-storage-options` for [stable storage options](interface.md#stable-storage-options)
on time series, clustered indexes and capped collection changes.
Use `--suite stable-cursor-options` for [stable plans and cursor disposal](interface.md#stable-plans-and-cursor-disposal)
including a mixture of live and retired identifiers.
Use `--suite stable-stream-options` for [stable watches and continuation limits](interface.md#stable-change-streams-and-continuation-limits)
on change streams and ordinary sorted cursors.
Use `--suite stable-hello-options` for [stable hello requests](interface.md#stable-hello-requests)
on an initial wire connection and through a configured client.
Use `--suite stable-exchange-options` for [internal and external exchange requests](interface.md#stable-exchange-declarations)
and independent checks of the two IDL readings.
Use `--suite stable-session-options` for [stable session selectors](interface.md#stable-session-selectors)
with parent and child session identifiers.
Use `--suite stable-transaction-options` for [strict transaction recovery](interface.md#strict-transaction-recovery)
on one private router. The stable field audit separates the matched
router event pairs from simple C commands.
Use `--suite stable-restrictions` for [stable fields with restricted use](interface.md#stable-fields-with-restricted-use)
on an ordinary create and unprepared transaction completion.
Use `--suite stable-shared-options` for [stable shared arguments](interface.md#stable-shared-arguments)
including signed clocks, statement retries, preferences and transaction read concern.

Use `--suite default-propagation` for [replica set defaults](interface.md#global-concern-defaults)
across elections and restarts. Use `--module test_default_propagation`
for offline checks of the same revision boundaries. The
[`default-admission` suite](interface.md#routing-and-rejection)
checks two-router refresh, config and data shard addressing and
the raw and C driver rejection cases.

Use `--suite declaration-booleans` and `--suite declaration-boolean-writes` for [the published optional Boolean parser cases](interface.md#optional-boolean-examples).
Use `driver-model --offline --suite uri-controls` for [the separate URI handle controls](interface.md#separate-uri-handle-controls).
Use `--suite renard-tables` for [the dated R80 checks](interface.md#dated-r80-tables) and [R40 neighbors](interface.md#r40-neighbor-controls).
Use `--suite epoch-parts` for [signed epoch shifts](interface.md#subsecond-displacement).
Use `--suite arithmetic-plans` for [arithmetic projections by engine](interface.md#arithmetic-projections-by-engine).
Use `--suite remainder-expressions` for [nonfinite operands and branch selection](interface.md#nonfinite-and-conditional-remainders).
Use `--suite round-boundaries` for [width and the leading digit](interface.md#width-and-the-leading-digit).
Use `--suite calendar-input` for year width and redundant time zone controls.
Use `--suite zone-arguments` for [time zone names and timestamp suffixes](interface.md#time-zone-names-and-timestamp-suffixes).
Use `--suite date-directives` for [input and output format directives](interface.md#input-and-output-format-directives).
Use `--suite bucket-scales` for [the two-decade partitions](interface.md#integer-coefficients-and-binary-scaling).
Use `--suite boolean-arguments` for the 21 BSON tags on the nine public read flags and their separate numeric controls.

Use `--suite declaration-find-documents` and `--also-suite scan-resume` for [find documents and saved positions](interface.md#find-documents-and-scan-positions).

Use `--suite exchange` and `--suite forwarded-options` for [private exchange and forwarded fields](interface.md#private-exchange-and-forwarded-fields).

Run `--suite shared-arguments --also-suite request-metadata --also-suite placement-versions --also-suite participant-options` for [shared request fields](interface.md#shared-request-fields).

Use `--suite x509` for [certificate login and its two declared string fields](interface.md#certificate-command-fields).

Use `--suite declaration-boolean-routing` for [optional Boolean fields on sharding and migration commands](interface.md#optional-boolean-examples).

Use `--suite resharding-fields` and `--suite preset-resharding` for [resharding field types and placement](interface.md#resharding-field-types).
Use `--suite reshard-decisions` for [immediate decisions and decisions after cloning starts](interface.md#resharding-decision-timing).

Use `--suite declaration-placement` for [collection identity and placement field types](interface.md#placement-field-types).

Use `--suite declaration-queries` for [external sources, shard selection and legacy query options](interface.md#query-source-and-target-types).

Use `--suite declaration-storage` for [record IDs, temporary names and replay options](interface.md#storage-field-types).

Use `--suite declaration-administration` for [parameter selectors and administration types](interface.md#administrative-field-types).

Use `--suite declaration-writes` for [bulk arrays and legacy write fields](interface.md#bulk-and-legacy-write-types).

Use `--suite declaration-transactions` for [transaction start and recovery token types](interface.md#transaction-field-types).

Use `--suite declaration-metadata` for [shared read fields, clocks and cursor terms](interface.md#shared-read-field-types).

Use `--suite declaration-hello` for [typed greeting options and follow-up checks](interface.md#typed-greeting-options).

Use `--suite declaration-sessions` for [session selector types and cursor survival](interface.md#session-selector-types).

Use `--suite declaration-privileges` for [unassigned role declaration checks](interface.md#typed-privilege-declarations).

Use `--suite declaration-encryption` for [typed encrypted field declarations](interface.md#types-in-encrypted-field-metadata) with synthetic identifiers.

Use `--suite declaration-identity` for [UUID and statement number BSON types](interface.md#typed-collection-and-statement-identities).

Use `--suite declaration-changes` for [atomic changes to catalog settings](interface.md#typed-catalog-changes).

Use `--suite declaration-catalog` for [typed release fields in the catalog](interface.md#typed-release-fields-in-the-catalog).

Use `--suite collation-catalog` for the [release grammar, rejected declarations and inheritance](interface.md#collation-grammar-and-catalog).

Use `--suite linguistic-collation` for [case, accents, variable characters and German dictionary and phonebook order](interface.md#linguistic-comparisons).

Use `--suite numeric-collation` for [digit runs and multikey ordering](interface.md#numeric-string-ordering)
on the wire and via the C collection APIs.

Use `--suite collation` for [string comparison](interface.md#collation),
including the raw and C `distinct` cases. The
`test_collated_sets` module checks the allowed representative of
each class before and after index construction. Use
`test_collated_projections` for [aggregation comparisons](interface.md#collated-projections),
set operations and nested expressions.

Use `--suite array-updates` for [nested updates](interface.md#updates-through-arrays).
It checks raw writes, the C collection APIs, conflict errors, images and
readback. Use `--module test_filtered_arrays` for a focused offline check.

Use `--suite strings` for string replacement and `--suite text-units`
for byte and code point boundaries. The latter separates empty
inputs, zero-width ranges and offsets at the end of a string.

For date parsing, select `date-input` to exercise the
[input grammar](interface.md#date-construction-parts-and-text)
with raw commands and C cursors. The `operator-constraints` suite
compares valid and invalid forms and checks the original rows
after the attempted operation.

## Quick offline iteration

For a focused edit run the relevant test modules by exact filename
without the `.py` extension. Repeat `--module` to include more modules.

```sh
scripts/mongodb_container.sh bash scripts/test_mongodb.sh check --module test_router_options
scripts/mongodb_container.sh bash scripts/test_mongodb.sh check --module test_cursor_outage --module test_cursor_outage_client
```

These diagnostic checks neither build a database nor open a deployment.
They compile the full registry only when a selected test needs it.
Unknown, empty and repeated selections fail. Use `check` with no module
selection for the complete offline gate. The deployment and commit
interruption commands always run that gate before connecting.

## Inspect a contract before execution

Use the one-way exporter without a server, driver build, or result
directory. For example, from the repository root run

```sh
scripts/mongodb_container.sh bash scripts/test_mongodb.sh export --case driver-modify-command
scripts/mongodb_container.sh bash scripts/test_mongodb.sh export --case ordered_first
```

The first history uses stored C options. The second includes a
synthetic peer and a write error. Every export includes the exact
symbolic inputs and expected predicates, the relevant clauses, their
review status and their pinned line references. Endpoint findings
stay out of the exported predicates. No runner imports the JSON.
Deployment setup is a separate named history, so use the runner for
profile selection, isolation and prerequisite ordering.

`mongodb-8.0-history-v1` is a single ASCII JSON line with sorted object
keys, compact separators and a final line feed. The SHA-256 includes
that line feed. The [manifest](histories.sha256) has one row per name
including synthetic peer cases. A report's `historySHA256` gives the
verified rows for its selection, once per name even when independent
deployments repeat a setup. The contract and harness digests still
identify the source files, including predicate implementations and
the adapter. A matching history digest alone cannot attest to those.

* `$type` names the record under [mongo80](mongo80), with all its
  fields. `$enum` names an enum member. In particular, a
  `terms.FreshPassword` record carries no credential. A reference
  keeps its symbolic binding until a checker processes that history.
* A `$fields` array preserves document order and distinguishes data
  keys from representation tags. Arrays keep their order. `$tuple`
  preserves a tuple. `$set` and `$frozenset` sort by canonical bytes.
* `$long` preserves BSON int64, `$integer` other model integers outside
  int32, both as decimal strings. `$doubleBits` is big-endian IEEE 754
  binary64 in hex. `$bytes` uses base64. Ordinary strings, booleans,
  int32 and null use JSON primitives. Unknown term types stop export.

After editing a source-derived rule or generator, review the affected
case exports and the changes in the manifest. The bundle command
compiles once for both the manifest and the coverage matrix. With
multiple available CPUs, one child exports the manifest while the
parent computes coverage. Either failure stops publication.
The command requires a new directory and computes the snapshot digest with the
candidate manifest. The live runner always hashes the installed files.
Check an independent export before copying either file.

```sh
(
  set -eu
  next=$(mktemp -d ./.mongodb-export.XXXXXXXX)
  trap 'rm -r -- "$next"' EXIT
  scripts/mongodb_container.sh bash scripts/test_mongodb.sh export --bundle "$next/proposal" &
  bundle=$!
  status=0
  scripts/mongodb_container.sh bash scripts/test_mongodb.sh export --manifest >"$next/second" || status=$?
  wait "$bundle"
  test "$status" = 0
  cmp "$next/second" "$next/proposal/histories.sha256"
  cp "$next/proposal/histories.sha256" "$next/proposal/coverage.md" spec/mongodb/8.0/
  git diff -- spec/mongodb/8.0/histories.sha256 spec/mongodb/8.0/coverage.md
  scripts/mongodb_container.sh bash scripts/test_mongodb.sh check
)
```

The offline check requires the full name set and all digests to
match. Before starting an endpoint or a synthetic peer, the runner
verifies the selected in-memory histories again. Commit the reviewed
contract before addressing any implementation gap.

## Evidence

[`origins.json`](origins.json) pins the upstream revisions. Follow the
source path and line number in an inventory record at the corresponding
revision to review it.

- The test-only [failCommand page](https://github.com/mongodb/mongo/wiki/The-failCommand-fail-point/e21c7d2c7c7fc3327280176518071f1f175b3d8b)
  supplies the server test controls outside the public command index.
  The extractor uses Git to fetch the pinned wiki revision and
  verifies the raw page against the source digest.
- The [manual source](https://github.com/mongodb/docs/tree/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source)
  supplies server behavior. The [command index](https://www.mongodb.com/docs/v8.0/reference/command/)
  includes two external tables. The extractor reads both and joins the
  index to every page in `reference/command/`. This retains `getMore` even
  though it lacks an index row. `getLastError`, `shardConnPoolStats` and
  `unsetSharding` have removal notices. Historical pages remain visible.
  The extractor also follows command-level internal, Atlas-only and
  deprecation notices. `coverage --command NAME` gives the pinned
  location of the notice and any referenced include. The matrix links
  to the notice independently of the command's witness status. An
  environment list that mentions Atlas does not establish exclusivity.
  The [command availability table](coverage.md#command-availability)
  separates general listings, tier restrictions, removals and special
  requirements. Inspect `deployments` with `coverage --command NAME`
  for the literal includes, resolved lines and `outcomesByProfile`.
  Those counts describe required outcomes. For observed verdicts see
  the [reference audits](validation/README.md). The three auditing
  pages use a general list that includes Community. The auditing
  feature page specifies Enterprise. The two config server transitions
  specify a router, the admin database and a minimum feature compatibility
  version of 8.0. For `abortMoveCollection`, `abortUnshardCollection`
  and `moveCollection` the reviewed restriction uses the matching
  `.rst` file because the literal `.txt` include is absent.
- The [MongoDB 8.0.38 release](https://github.com/mongodb/mongo/tree/11d6674e73e4b36060314e68d7a12656d6a12aab)
  supplements the manual with declarative interface definitions and
  published tests. The release must match the reference binary version.
  Each selected file is independently hashed. Eligible sources are
  `.idl` declarations and published `*_test.cpp` assertions under
  `src/mongo`, test data or scripts under `jstests`, and the
  [BSON depth declarations](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/src/mongo/bson/bson_depth.h#L36-L69)
  referenced by the `maxBSONDepth` IDL. Only this specific header is eligible.
  The extractor uses PyYAML's node representation in the build container.
  It reads these files without compiling or executing upstream code.
  A release test can specify a narrower
  versioned outcome. A single live response cannot.
- The [JSON Schema page](https://www.mongodb.com/docs/v8.0/reference/operator/query/jsonSchema/)
  names a specific [draft 4 validation document](https://www.ietf.org/archive/id/draft-fge-json-schema-validation-00.txt).
  Verify the manual's include, the draft reference and the archived text.
  Apply the MongoDB omissions and BSON extension first.
- The [driver specifications](https://github.com/mongodb/specifications/tree/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source)
  define driver protocols. The [8.0 wire version](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/wireversion-featurelist/wireversion-featurelist.md)
  must agree with `WIRE_VERSION_8_0` in
  [libmongoc](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/src/mongoc/mongoc-client-private.h#L76).
  The contract targets 8.0 with wire version 25. Stable API v1 is a
  separate, optional request setting.
- [C driver 2.6.1](https://github.com/mongodb/mongo-c-driver/releases/tag/2.6.1)
  supplies the public headers, generated option parsers, client logic and
  upstream unified test definitions. Features for newer server versions and
  other deployment profiles require explicit gating. Client return values
  and command replies have different obligations.

[`sources.sha256`](sources.sha256) locks documentation bytes. For
examples referenced through the manual's `code-examples/tested` link,
lock the link itself and the selected files under `content/code-examples/tested`
at the same docs revision. Re-extraction checks the link and each
referencing directive without executing any of these files. The release
archive has its own digest in `origins.json`. [`inventory.sha256`](inventory.sha256)
covers the locks and generated files. Regeneration reads only these sources.
No server, recorded response, Mako code or legacy compatibility inventory
is a source.

## Inventory format

Each [inventory](inventory/) file contains one JSON object per line.

| File | Extracted evidence | Limits |
| --- | --- | --- |
| `versions` | Server family, driver release and wire version | No promise about minimum supported versions |
| `source_lines` | Line counts of pinned documents and cited C driver files | Offline checks reject out-of-range citations. Regenerate for a newly cited driver file. Only source verification checks the text. |
| `gridfs` | Seven upload inputs with byte counts, chunk sizes, metadata and optional legacy checksums | The extractor checks the published chunk sequence for each input |
| `gridfs_downloads` | Four download failures, starting with the same ten-byte file | Apply the two changes to chunk sizes with separate ordered updates |
| `causal_programs` | 18 [causal write examples](interface.md#published-causal-writes) covering all ten write commands | Check operation time, session identity and the scope of the wildcard helper |
| `snapshot_programs` | 13 [snapshot examples](interface.md#published-snapshot-reads) on a single voter | Check two views, reply time, getter, saved time, reads, writes and transaction rejection |
| `snapshot_errors` | 12 [snapshot rejections](interface.md#snapshot-rejections) | Verify server error origin, callback pairing and data after rejection |
| `commit_programs` | Ten [commit schedules](interface.md#published-commit-sequences) | Check public transaction states, causal bounds, command order, error labels and final data |
| `commands` | Name, declaration line, index category, removal version, field tables, additional first arguments and write concern classifications | A table can describe input, output or a nested object. The field ledger resolves placeholders. Includes and prose may describe more fields. |
| `declarations` | One binding decision per manual command, then the transitive closure of IDL structures, enums and BSON types | The release also declares generic arguments and replies. Internal fields, ignored fields and textual defaults retain their qualification. Missing declarations imply no default behavior. |
| `syntax` | Command templates, selected nested inputs, flags and pattern cells for pages without standard tables | The manual supplies the positions and names. Reviewed forms describe positive inputs to the checker. |
| `operators` | Page, directive kind, symbol, line and explicit scope notices | A page may declare multiple roles or none |
| `references` | MQL index and shared table references by role, symbol and line | A role mismatch stays unresolved even for the same name |
| `stable` | Version 1 command and operator declarations, version notes and explicit stage exclusions | Method names and database command names belong to different roles |
| `client` | Installed C headers, build-file lines, include paths from `mongoc.h` and declaration locations | A null path means the umbrella header does not expose the file |
| `functions` | C prototypes, expansion sites, annotations, conditions, function deprecations and individual documentation paths where present | A declaration does not ensure a linkable symbol or a modeled call |
| `options` | Recognized keys grouped by generated C option parser | Parsers can forward additional options |
| `suites` | Schema version, test count and operation names of unified JSON suites shipped with libmongoc | Discovery alone executes no tests |
| `unified` | Source lines, requirements, operation sequence, expectation counts and the audited assertions of each published case | A candidate still needs a model and independent execution |
| `assertions` | One entry per case containing paths to individual [assertions](#published-assertions) and their source review status | A case can have any combination of modeled, partial, open, gated or ignored sites |
| `collection_batches` | Initial documents and arguments for selected collection bulk cases | The model computes the expected effects and rebinds each namespace |
| `runner_crud` | Inputs for the mixed batch, unordered inserts and writing pipeline in the runner examples | The replacement validation and local session examples share independently audited programs |
| `published_reads` | Estimated count, view and database aggregate inputs from the unified suites | A clean local collection and a primed session cache are separate profiles |
| `time_series` | Three collection-management examples with checked arguments, events and returned dates | Use isolated collection names and keep both published duplicate identifiers |
| `clustered` and `clustered_dates` | Three C collection-management cases and the manual's dated orders | Cross-check declarations, command events, result types and the strict date predicate |
| `wildcard_products` | The 8.0 manual's product documents, projections and selectors | Add explicit identifiers, check hinted and ordinary reads, repeat after restart |
| `storage_options` | Collection and index configuration arguments from C unit tests | Preserve the WiredTiger prerequisite and check only the public declaration surface on Mako |
| `search_indexes` | Arguments, started command and error predicates for 8.0 replica examples | Uses collection commands and aggregation on a self-managed deployment. No hosted success credit. |
| `examples` | Version gate and assertions audited against the client model in selected CRUD and change stream suites | Checks only listed assertions, including multi-namespace bulk writes and image delivery |
| `decimal` | Decimal128 source vectors verified during extraction against the value model and BSON codec | Counts each case once. Lossy text is checked separately from lossless BSON. |
| `bson_tags` | Signed query selectors and aliases joined to native libbson bytes and enum names | Each row records manual and header lines, deprecation and an optional storage witness. |
| `oid_times` | Four ObjectId time assertions extracted from libbson C tests and checked against the time model | Includes the cases conditional on a 64-bit time type |
| `bson_time` | Six libbson time declarations with header locations, argument lists and return types | Separate from the libmongoc entry-point totals |
| `derivative` | Three hourly rates extracted from the manual's paired readings and checked as doubles | The last rate distinguishes the order of unit scaling and division |
| `scores` | Five student score arrays with median and quartile outputs extracted from two published examples | The evaluator must satisfy both results for every student |
| `hashed_keys` | A published signed 64-bit key and an equivalence class of numeric inputs | Finite index examples only |
| `script_averages` | Four groups from the script and built-in average examples | Keep both decimal strings. The sample movie data are outside the contract. |
| `split_events` | Payload sizes and fragment counts from the manual example and driver test 19 | ASCII strings expand at the BSON boundary. The driver case checks only the two fragment headers and stream calls. |
| `schema` | JSON Schema keyword names, input types, argument forms, line numbers and named omissions | The integer type omission applies to a type name, separate from the six omitted keywords |

Names, fields and test counts measure extraction only. Every unmodeled item
stays open. Field names need context, types, constraints and failure behavior
before a rule can use them.

The [decimal source audit](../../../tests/mongodb/contract/decimal_corpus.py)
loads eight files from libbson's pinned corpus. It checks 606 valid BSON
examples, 319 alternate text forms and 131 parse errors. The independent
`bson-decimal` suite checks selected values against an endpoint.

The [driver source audit](../../../tests/mongodb/contract/examples.py)
translates selected public CRUD test inputs through the client model
without opening a socket. It checks constrained command fields, result
fields and final document state where specified. For example, the
[sorted update test](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/tests/json/crud/unified/updateOne-sort.json#L54-L148)
has a server version precondition. Earlier-server tests retain an explicit
disposition. The [bulk audit](mongo80/bulk_client.py) also checks the
driver's versioned bulk examples for ordering, namespace reuse, counts,
upserts and partial results. Each of the ten [image scenarios](mongo80/stream_image_client.py)
has a corresponding [C driver test](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/tests/json/change_streams/unified/change-streams-pre_and_post_images.json).
The extraction checks the replica set guard, setup, watched option,
update, aggregate command and expected image or server failure.
An open row is a known omission.
A successful audit does not imply that all events or server
profiles in an upstream suite were tested. Only metadata is generated.

### Write concern admission

Run `--suite write-concern-options` on the MongoDB target for
[command admission](interface.md#command-admission-with-an-explicit-write-concern).
Use `--suite live-quorum` for the in-flight build change. The field
ledger keeps the [ordinary and time-series tables](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/libs/write_concern_all_commands.js#L85-L4193)
separate. The `writeConcern` entry under `coverage --command NAME`
shows their original decisions and the raw request obligations.
For example, the [time-series updateUser reference](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/libs/write_concern_all_commands.js#L4179-L4182)
names updateRole. Preserve this as `otherCommand`. A skip, a test
definition or a reference alone supplies no live coverage.

Use `--suite concern-rejections` for the [paired requests](mongo80/concern_rejections.py).
Each selects an omission control and adds only `writeConcern: {w: 1}`.
The predicted error is tested independently of the release skip label.
The plain operation and any later checks still have to pass. This
includes a getMore on the original live cursor and an fsyncUnlock after
the rejected unlock. The separate `member-discovery` fixture checks
that the rejected replSetInitiate leaves a member unconfigured before
the successful initiation of all four members.

### Test commands

Run `scripts/mongodb_container.sh bash scripts/test_mongodb.sh run memory --suite failpoints`.
Choose `durable` or `mongodb` for another independent run. The
[test protocol](interface.md#server-test-controls) first checks that
ordinary startup rejects the administrative control. Each remaining
history has a private server with `enableTestCommands=1`. Failures
cannot carry state into the next history. The deployment counts,
public command matrix and default server process exclude the test
interface. The history manifest still covers every test step.

For `failpoint_delay` the timer starts immediately before writing the
request and stops when the reply has been decoded. Both minimums are
strict. An early reply still fails the step and history. Only after
checking the expected reply may the runner record `elapsedNS` and
continue on that socket to check later commands, cleanup and readback.
An unexpected reply or transport failure stops the history. The auditor
checks the schedule, threshold, failure order and credit for later steps.

### Server faults

Run `scripts/mongodb_container.sh bash scripts/test_mongodb.sh run memory --suite server-faults`.
Choose `durable` or `mongodb` separately. The private replica set
and isolated standalone processes enable test commands and use
the real C driver. The
[control protocol](interface.md#published-server-faults) checks the
installation, application behavior and cleanup in one history.
Use `--case native-driver-overload_loop_0` to select one case and
its bootstrap. A missing cleanup acknowledgment stops the group.
The replica bootstrap uses separate sockets to distinguish failure
before commit from a lost response after commit. A later retry alone
cannot establish which write succeeded.

Each `serverHistory` in the [assertion index](inventory/assertions.jsonl)
names a supplemental program. The primary C history keeps its own
fast relay check. A relay alone cannot verify server installation.
The default run and command page counts exclude these programs.

Two additional standalone programs exercise the explicit compaction
retry limit. Select `--case native-driver-maintenance_retry_0` for
restart or `--case native-driver-maintenance_retry_1` for immediate
stop. Their source is the release workload, separate from the unified
test index. The `compactionAttempts` records count simple calls per
successful transition. The ordinary `maintenance` suite runs without
injected errors.

### Router faults

Run `scripts/mongodb_container.sh bash scripts/test_mongodb.sh run memory --suite router-faults`.
The `durable` and `mongodb` targets take the same option independently.
This [two-router test](interface.md#pinned-router-faults) isolates
each control from the other router and checks cleanup against the
original server ID. A bootstrap failure blocks dependent transactions.
Use `--case test-routers-init` to check isolation alone. This opt-in
profile is separate from ordinary router and transaction coverage.

### Discovery faults

Run `scripts/mongodb_container.sh bash scripts/test_mongodb.sh run memory --suite discovery-faults`.
Select `durable` or `mongodb` independently. This [handshake
test](interface.md#installed-discovery-faults) starts a private control
client and an application pool. The application name selects only
the pool in the named cases. An insert failure during cancellation
uses the source's unfiltered command on a private member. Cases
cover a standalone, one replica member and one router. The last two
reuse the corresponding private bootstrap. The seven private peer
scripts remain available under `driver-model` for isolated checks
of callback delivery and logging. The 19 [installed recovery
controls](interface.md#installed-recovery-controls) cover handshake,
monitor and application errors. The default suite retains the
independent relay histories.

### Pool faults

Run `scripts/mongodb_container.sh bash scripts/test_mongodb.sh run memory --suite pool-faults`.
Select `durable` or `mongodb` separately. This opt-in [pool
test](interface.md#server-controls-for-public-pool-events) uses
the same pinned public Python observer described below. Each
program has a private process. A separate client installs the
published control, checks the entry count and disables it.
Eight [recovery programs](interface.md#pool-clear-counts-during-recovery)
also count public notifications. Use `pool-events` for the fault-free
streaming case and the independent relay observations.

### Authenticated retries

Run `scripts/mongodb_container.sh --staged bash scripts/test_mongodb.sh run mongodb --offline --suite authenticated-retries`.
The fixture owns a new TLS replica, a temporary account, a setup
client and one named application client per program. Test commands
are enabled only within the fixture. The application client installs
the control. The separate setup client disables it, checks the entry
count and reads the final collection. No credential or raw error
is saved in a verdict.

In each pair of published
[reads](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/tests/json/retryable_reads/unified/handshakeError.json#L67-L253)
and [writes](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/tests/json/retryable_writes/unified/handshakeError.json#L1-L274)
both operations specify a closed connection. The second description
mentions ShutdownInProgress. Execute all 52 literal cases. Add 26
independent controls that actually send code 91, with the server
RetryableWriteError label for writes. These controls receive no
extra published assertion credit. Preserve the 30-second server
selection timeout. The separate shutdown controls request a one-second
heartbeat so that a new monitor observation can arrive before each
selection deadline.

The [C runner](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/tests/unified/runner.c#L1495-L1501)
skips pool event assertions. The pinned PyMongo observer checks
four checkout starts, the failed ping, exactly one successful
application command and final data. It excludes configuration
and sensitive authentication events per the
[unified format](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/unified-test-format/unified-test-format.md#L3095-L3106).
Index names come from the keys of the public index_information
result. A saved change stream stays open through the final check.
This suite supplies no evidence of libmongoc pool event delivery.

### Authentication monitoring

Run `scripts/mongodb_container.sh --staged bash scripts/test_mongodb.sh run mongodb --offline --suite authentication-monitoring`.
Each program owns one TLS standalone. The setup client restricts a
single fault to authentication on the application connection. The
[five discovery tests](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/tests/unified/runner.c#L99-L107)
require an unsuccessful first insert, a single transition to Unknown,
a single pool clear and only the successful insert event. A fresh
read checks the exact final collection. The two connection pool
programs distinguish failure on checkout from background connection
creation. Only the checkout case requires an exact order of events.
All seven use the public Python observer. The C runner exclusions
remain attached to their source rows.

### Shard admission

Use `--suite shard-quantiles` for [percentile merges across two owners](interface.md#percentiles-across-owners),
including a shard with no numeric input and group batches through the C driver.

Run `scripts/mongodb_container.sh bash scripts/test_mongodb.sh run mongodb --offline --suite shard-admission`
for [default write concern on an incoming replica](interface.md#default-write-concern-at-shard-admission).
Each case starts with a fresh private cluster. Only the unregistered
candidate changes process roles. This fixture requires MongoDB.

### Shard transactions

Use `scripts/mongodb_container.sh bash scripts/test_mongodb.sh run mongodb --offline --suite transaction-lookup`
for [transactional joins](interface.md#transactional-joins-across-shards).
The suite checks six routed histories, a direct participant and five
libmongoc programs on an isolated cluster. The two collections are
sharded. Their joins exercise both existing and new participants.

Use `scripts/mongodb_container.sh bash scripts/test_mongodb.sh run memory --suite shard-statistics`
for [router and primary counters](interface.md#transaction-accounting-by-role).
The cases distinguish contact from commit participation and separate
preparation from execution of the statements.

Run `scripts/mongodb_container.sh bash scripts/test_mongodb.sh run memory --suite router-recovery`
to check [commit recovery](interface.md#commit-recovery-on-another-router)
in both directions with two live routers. The persistent
`shard-transaction-recovery` suite also checks the recovery counters
on a replacement router after an acknowledged transfer.

Run `scripts/mongodb_container.sh bash scripts/test_mongodb.sh run memory --suite shard-transactions`.
Use `durable` or `mongodb` for separate checks. A config shard,
one private data member and a router share one deployment. Four
[wire histories](interface.md#transactions-on-the-second-shard)
and two C programs use independent application databases. The
wire histories also read each member directly in quiescence to
detect a wrong owner. Six [shared snapshot histories](interface.md#a-snapshot-across-two-primary-shards)
also place one collection on each member. A separate write before
the transaction's first read from the second member detects a late
snapshot. Four [transfer histories](interface.md#a-transfer-with-two-writers)
write on both members, check both outcomes and repeat an acknowledged
commit with the same transaction identity. Four further
[C transfers](interface.md#c-driver-transfer-across-databases) exercise
the public transaction options, collection handles, pin, callbacks
and fresh readback in both directions.

Run `scripts/mongodb_container.sh bash scripts/test_mongodb.sh run memory --suite transfer-loss`
for [commit request and reply loss](interface.md#commit-request-and-reply-loss).
Twelve scenarios exercise the public driver through a loopback relay.
Each samples the visible balances before and after explicit retry.

Use `run memory --suite transfer-handoff` for
[commit recovery through another router](interface.md#losing-access-to-the-first-router).
This private profile combines two writable shards with two router
addresses. Each transfer establishes a causal snapshot after reading
both initial balances. The relays interrupt only a single client's access.
For the combined direct, interrupted and alternate-router C checks use
`run durable --suite transfer-clients`. The two profiles retain separate
bootstraps and share one driver build.

Run `scripts/mongodb_container.sh bash scripts/test_mongodb.sh run durable --suite shard-transaction-recovery`
or use `mongodb` for the independent source check. The six
[restart cases](interface.md#recovery-of-a-two-shard-transfer)
use a separate paired deployment per case. Neither the in-memory
target nor the fast suite runs these histories.

Run `scripts/mongodb_container.sh bash scripts/test_mongodb.sh run durable --suite transfer-restart`
or use `mongodb` for the independent source check. These six
[interruptions](interface.md#interrupting-a-two-shard-commit) leave
the commit reply unread and stop both private voting processes
before the router. The report records the delay and the outcome of
each completed snapshot check in `interruptedCommits`.

Use `run durable --suite transfer-member-restart` or
`run mongodb --suite transfer-member-restart` for the twelve
[single voter interruptions](interface.md#interrupting-a-single-voter).
Each report identifies the restarted member. Direct hello responses
check the continuity of its peer.

Run `scripts/mongodb_container.sh bash scripts/test_mongodb.sh commit-boundaries --offline`
to exercise [known commit boundaries](interface.md#known-commit-boundaries-on-durable-mako).
This separate test uses an instrumented coordinator for the first
process lifetime only. It checks eighteen schedules against locked public
histories plus the private storage invariants. The controller interrupts
both voters together, the config member alone or the data member alone.
Reports go under
`durable-boundaries` and receive no API coverage credit.

### Driver helpers

Use `driver-model --offline --suite library` for the
[fixed topology and round-trip cases](interface.md#server-choice-from-fixed-topology-descriptions).
The same driver suite includes the [SDAM phase checks](interface.md#discovery-and-monitoring-phases).
It also checks [known, readable and writable servers](interface.md#known-readable-and-writable-servers).
Use `run mongodb --offline --suite topology-snapshots` for live pool snapshots.
For the [earlier integration cases](interface.md#earlier-integration-cases)
use `run mongodb --offline --suite monitor-recovery --also-suite pool-faults`.
Use `run mongodb --offline --suite selection-samples` for PyMongo's
in-memory distributions, original fractional samples and a live
nearest read. The existing `router-selection` suite measures live load.

Run `run mongodb --offline --suite ocsp --audit-report` for the
[72 server certificate cases](interface.md#ocsp-for-the-tls-server-certificate).
The test container supplies Python cryptography and the OpenSSL CLI.
All certificates and revocation responses are generated locally.
Run `driver-model --offline --suite uri-settings` for the parser
conflicts that do not require a server.

Run `run mongodb --offline --suite enumerate-catalog` for [index and
database enumeration](interface.md#database-and-index-enumeration).
Use `--also-suite enumerate-collections` for the related collection checks.

Run `run mongodb --offline --suite enumerate-collections` for
[collection names and cursor metadata](interface.md#collection-enumeration-by-topology)
on standalone, primary, direct secondary and mongos connections.

Run `run mongodb --offline --suite uuid-binary` for the
[UUID representations](interface.md#uuid-conversion-and-binary-subtypes)
and `driver-model --offline --suite bson-prose` for the matching C
binary operations.

Run `run mongodb --suite dbrefs` to check raw reference documents,
model conversion and explicit lookups. Pair this with
`driver-model --suite bson-prose` to exercise the separate
[libbson key and Extended JSON checks](interface.md#dbrefs-and-extended-json).

The [generic command checks](interface.md#generic-commands-and-cursors)
use libmongoc and the pinned Node driver for the optional cursor API.
Run `run mongodb --suite generic-commands` to isolate these histories.
The [index](inventory/generic_commands.jsonl) links each upstream test
to one history. Additional cases cover transaction and command concerns,
changing cursor options, read preference forms and operation deadlines.

Run `scripts/mongodb_container.sh bash scripts/test_mongodb.sh run memory --suite driver-helpers`.
Choose `durable` or `mongodb` for an independent run. This suite
uses the same verified Python archives as [pool events](#pool-events).
Each [GridFS download](interface.md#metadata-retries-and-file-revisions)
has its own replica. Programs with a server control use a private test
process. The private download clients use a 500 ms heartbeat
interval to limit detection latency after a failure. The
[monitoring options](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/server-discovery-and-monitoring/server-monitoring.md)
of the discovery examples stay independent. Run `--offline`
once all sources and drivers are cached.

The inventory links each operation to its helper history and retains
the primary C history. A passing helper can establish the result of
one published operation even if the C driver offers only the underlying
steps. Report these results separately from C API coverage.

The suite also checks [literal file identifiers](interface.md#literal-gridfs-identifiers),
bucket write concern errors, and plural index drops in a causal
session and after a write concern fault. Expect a private standalone
or replica for each of these checks.

The nine [overload programs](interface.md#client-backpressure) use the
[Rust driver](https://docs.rs/mongodb/3.11.0/mongodb/sync/struct.Collection.html)
for the optional collection methods. The first run builds a separate
[observer](../../../tests/mongodb/contract/rust-observer/Cargo.toml)
with `cargo build --locked`. With `--offline` Cargo uses the local
registry cache. Only these histories need the observer. The report
records its driver version and executable hash. The Python client
manages the fault and reads the final state independently.

One transaction uses the [private router pair](#router-faults).
It checks the error name and labels on the exception returned to
the application by `insert_one`. Both published copies refer to the
same [interrupted operation](interface.md#published-pin-transitions).

The [map-reduce case](interface.md#write-concern-failures-at-the-client-boundary) uses the
deprecated [PyMongo 3.13 collection method](https://pymongo.readthedocs.io/en/3.13.0/api/pymongo/collection.html#pymongo.collection.Collection.map_reduce).
The [observer](../../../tests/mongodb/contract/map_observer.py) verifies
the archive digest and runs the pure Python files from the zip in a
separate interpreter with site packages disabled. This adds a single
archive to the offline cache. No package installation is required.

### Java observers

Use `run mongodb --suite trace-client` for the
[trace relationships](interface.md#opentelemetry-client-examples).
This selection and `driver-helpers` use the
[synchronous Java driver](https://www.mongodb.com/docs/drivers/java/sync/current/logging-monitoring/open-telemetry/)
5.17.0, Micrometer and an in-memory OpenTelemetry exporter. The first
run obtains the [pinned dependencies](origins.json), including an
x86-64 Linux Temurin 21 runtime and the Eclipse compiler. The
[observer](../../../tests/mongodb/contract/java_observer.py) extracts
the verified runtime into a temporary directory and compiles the
reviewed source there with annotation processing disabled. No system
JDK or external collector is needed. Subsequent runs accept `--offline`.
The report records each archive identity and the executable digest.

The [SOCKS5 examples](interface.md#socks5-client-examples) use the
same runtime. Run `run mongodb --suite socks-client` once to cache
the additional verified test fixture. Its digest is checked again
before each private listener starts and when auditing a report.

### Pool events

Run `scripts/mongodb_container.sh bash scripts/test_mongodb.sh run memory --suite pool-events`
for the [connection pool histories](interface.md#background-pool-creation-and-interruption)
and [supplemental subscriptions](interface.md#initial-pool-state).
Use `durable` or `mongodb` in a separate invocation for that target.
The first run obtains two verified Python archives. Subsequent runs
can add `--offline`. The adapter loads the Python modules from the
archives, without installation or native extensions. The build image
uses Python 3.12. [PyMongo 4.20.3](https://pymongo.readthedocs.io/en/4.20.3/api/pymongo/monitoring.html)
exposes the needed public callbacks. It supplies observations only.
The source of assertions remains the driver specifications and the
audited libmongoc tests.

This is a separate gate. Neither `run memory` with the default suite
nor `driver-model` executes it. The history manifest and source ledger
include these cases. Keep their verdict and driver identity separate
from the main deployment numbers. Each interruption example gets a
fresh replica and a separate connection for its final read.
The primary change example uses three private voters and runs only
on durable Mako and MongoDB. Its [period question](interface.md#rediscovery-after-primary-stepdown)
keeps those runs under source review even when every observation passes.

Both pool suites also exercise [structured log identifiers](interface.md#public-log-identifiers).
`pool-events` includes two command examples and successful heartbeats on
a standalone, a three-member replica set and a router. `pool-faults`
uses a dedicated test process for each failed heartbeat example.
The observer filters records by the public opening event's topology
identifier. These observations do not change the C driver's skip list.

### Driver specification sources

The [inventory](inventory/driver_scope.jsonl) includes every Markdown,
reStructuredText and plain text file under
[`source/`](https://github.com/mongodb/specifications/tree/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source).
The extractor checks the sorted relative path list against the pinned
Git tree. The [source lock](sources.sha256) also checks each file's
contents. To reproduce the path digest with the specifications Git
repository available locally, use this command in that repository.

```sh
git ls-tree -r --name-only 49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d:source |
  grep -E '\.(md|rst|txt)$' | LC_ALL=C sort | sha256sum
```

Of 163 files, 54 are conversion notices. The original DBRef notice
points to a missing directory. Its resolved target is the pinned
[`dbref/dbref.md`](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/dbref/dbref.md).
The deprecated bulk API in `driver-bulk-update.rst` remains separate
from the current CRUD bulk write requirements. The path categories
distinguish 55 specification files and 43 test documents from the
indexes, build requirements, benchmarks, infrastructure and guidance.

Use the [source table](coverage.md#driver-specification-sources) for
sections whose heading explicitly names prose tests. Inspect
`driverSources.files` in the JSON `coverage` output for section
boundaries, intersecting rule IDs and candidate lines for review.
The prose scan counts uppercase MUST, SHALL, SHOULD, MAY, REQUIRED,
RECOMMENDED and OPTIONAL outside Markdown headings, fenced code and
change logs. It also checks the deprecated reStructuredText file for
those terms. Each line contributes at most once. The inventory skips
conversion notices and dependency metadata for this scan.

The [requirement review](driver-review.md) also includes uppercase
terms inside fenced examples and declarations. This adds 246 source
lines, including 102 in the CRUD declarations. Inspect the
[review ledger](driver-review.json) for each decision. Within a
reviewed document, classify each candidate exactly once. Record
remaining conditions and name the relevant rule IDs. The review
checker validates these links, requires an independent rule for a
dispute and rejects duplicate, missing or unrelated line numbers.
The JSON coverage report includes a separate `driverReview` summary.
Use `status` for line counts and `byEntry` to count each grouped
decision once. The [queue](driver-review.md#review-queue) links to
the remaining work by document. Initial classification covers all
flagged lines. Partial coverage and open behavior still require work.
The [case review](completion.md#driver-prose-and-source-review) also
records type and name checks on the pinned runner inputs.
Regenerate the table with the pinned inventory and rule registry.

```sh
scripts/mongodb_container.sh bash scripts/test_mongodb.sh driver-review > spec/mongodb/8.0/driver-review.md
```

The counts are a way to locate source text. One requirement may span
several lines or lack a modal keyword. A single line may describe more
than one rule. A rule using another authority may cover a case without
citing that line.
Keep individual executable links and verified results independent of
the count of overlapping source ranges.

The [test plan table](coverage.md#driver-test-plans) tracks a second
set of headings containing “test plan” or “testing plan”. A plan may
contain a prose section or a pointer to a companion document. Do not
add the two counts. The source extractor skips fenced code and change
logs, resolves local Markdown document links and checks each target
against the pinned tree. For the staleness plan it also resolves the
filename in inline code.

Each plan has a [review entry](../../../tests/mongodb/contract/driver_plans.py).
The `driverSources.testPlans` array in `coverage` lists the line range,
resolved files, all rules citing that range and a selected example.

* **Direct** means that the example cites a line of this plan.
* **Linked** means that the example cites a file named by this plan.
  No rule is credited to the referring section by following a link.
* **Related** points to other text in the same specification family.
* **Open** means no example was selected. New direct citations to an
  open plan must be reviewed before the inventory check can pass.

These are document relationships. For example, a rule for ordinary
indexes cannot establish the hosted search index scenarios in the same
plan. Lists without either heading still need a separate review.

### Published driver cases

Inspect a unified JSON file from the pinned C driver. Append a
zero-based index to select one case. The output includes a permanent
source link, the file and case requirements, and the operations
inside callbacks and thread bodies.

```sh
scripts/mongodb_container.sh bash scripts/test_mongodb.sh coverage --upstream 'crud/unified/bulkWrite-comment.json#0'
```

The [extractor](../../../tests/mongodb/contract/unified.py)
checks the file, case and operation keys against the
[1.30 schema](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/unified-test-format/schema-1.30.json).
It projects these keys and required fields without performing complete
JSON Schema validation. Apply the [published requirements](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/unified-test-format/unified-test-format.md#L300-L386)
as alternatives within a scope. Require both scopes to admit the same
version and topology. Skip instructions take precedence. Compare
version components numerically and require separate review for
patch-specific 8.0 ranges.

A candidate admits at least one ordinary single, replica or sharded
8.0 profile under the declared requirements. A conditional case
needs additional settings, a load balancer, authentication, encryption
support or another dependency. Both groups can have further setup
requirements in the operations themselves. Only `checked` identifies
assertions audited against model predictions. Inspect the
[group totals](coverage.md#published-c-driver-tests) separately
from deployment and public API counts.

When a row has a `history`, the compiler checks that its name resolves
to exactly one registry. For a deployment it also checks the selected
topology against the ordinary profiles in the published requirements.
Use `export --case NAME` to inspect the input and the obligations.
For example, `crud/unified/client-bulkWrite-mixed-namespaces.json#0`
maps to `driver-crud_client-bulkWrite-mixed-namespaces_0`.
All 238 ordinary CRUD candidates have distinct histories. Of these, 229
use a deployment and nine use a synthetic peer to supply a fault or
reply. The other 126 cases require a different server version. Links
and source checks convey no deployment verdict.

The `api-programs` suite covers 35 ordinary [versioned CRUD programs](inventory/api_programs.jsonl)
and two [versioned transactions](inventory/api_transactions.jsonl).
The four other cases in `versioned_api` require explicit startup
parameters. Their links point to a private peer and retain the
published conditions in the export. See the
[Stable API rules](interface.md#stable-api-selection) for the
distinction between a server version and a declared API version.

### C runner exclusions

The pinned [unified runner](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/tests/unified/runner.c#L45-L189)
has a static skip table. Rebuild [its index](inventory/runner_skips.jsonl)
from the C source, with each selector's line, scope and number of cases.
Match exact file descriptions first, then test descriptions. Preserve
duplicate selectors and unbound entries. The case index records the
first applicable line. Use `coverage --upstream 'sessions/unified/snapshot-sessions.json#1'`
to see both the published test and its runner exclusion.

These exclusions describe the upstream C runner. A published case can
still define a requirement for the interface. A public command helper
can exercise some of these requirements. Check its actual coverage in
the assertion index. An absent exclusion gives no evidence that an
upstream test was run. Version requirements, test-level `skipReason`,
environment checks and private peer profiles have independent meanings.

### Published assertions

The [assertion index](inventory/assertions.jsonl) uses JSON Pointers
into each pinned test file. Run the following command to see the
operation, group and event entries for an individual case.

```sh
scripts/mongodb_container.sh bash scripts/test_mongodb.sh coverage --upstream 'mongodb-handshake/metadata-not-propagated.json#0'
```

The [operation rules](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/unified-test-format/unified-test-format.md#L849-L884)
contribute one site for each operation, including thread bodies and
transaction callbacks. For an implicit success the path points to
the operation. For an explicit result, error or ignore it points to
the corresponding field. Each collection outcome has a site.
Each [event group](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/unified-test-format/unified-test-format.md#L983-L1006)
and log group has a site for sequence requirements and a site per
member. An empty group is still an assertion. A site may constrain
several nested fields. The counts measure these sites.

| Status | Meaning |
|---|---|
| Modeled | A reviewed source audit maps this assertion to a named history. Check the separate execution report for a verdict. |
| Partial | A specific narrower check is available. For example a socket records connections while a pool callback is still missing. |
| Open | The assertion needs individual review or a witness. Case-level evidence alone leaves this status open. |
| Gated | A prerequisite, version restriction or author skip prevents application here. The case records the reason. |
| Ignored | The source expressly suppresses the operation result and error. |

The [checker](../../../tests/mongodb/contract/obligations.py)
reconciles the pointers with the case inventory. Every modeled or
partial site must carry the audit label that justifies it. Review
the [totals by family](coverage.md#published-assertions) separately
from command coverage. An entry with all sites modeled may still have
open setup, helper, server or operating profile requirements.

Use [published assertion evidence](validation/README.md#reading-published-assertion-evidence)
for the execution status by source pointer in a reconciled audit.
Keep the outcome of a separate deployment control distinct from
the source case that requires an unavailable service.

### Exact published examples

Run `scripts/mongodb_container.sh bash scripts/test_mongodb.sh run memory --suite published-examples`.
Use `durable` or `mongodb` in separate runs. This selects four existing
C histories with ten narrower assertions. The same assertions also
run in their ordinary suites and full checks.

For each [snapshot array](interface.md#published-snapshot-reads) the API
requires the right multiset. The example also specifies a particular
sequence. For the unsorted [array update](mongo80/collection_bulk.py),
the modified count and final documents must agree on one legal match.
The example also singles out one of the two choices.

After checking the API result, evaluate the stricter predicate on
that same observation. The report records its suite, JSON Pointer,
history, step, rule and a Boolean in `publishedExamples`. It saves
no values. The aggregate `publishedExampleVerdict` is `matched`,
`different` or `incomplete`. A permitted variation keeps the API
step successful and sends the run to source review (exit 3). An
API failure fails the run (exit 1). A missing check on an otherwise
successful run is a harness error. A match establishes only this
execution of the example.

### Public C declarations

The [header extractor](../../../tests/mongodb/contract/c_headers.py)
starts from the pinned [installation list](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/CMakeLists.txt#L699-L752).
Trace the include graph from `mongoc.h`, deduplicate paths and expand
the two [GridFS accessor macros](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/src/mongoc/mongoc-gridfs-file.h#L29-L57).
Use the 769 declarations reachable through the public include for
call coverage. The 52 installed headers also declare a separate
OpenSSL implementation constructor outside this graph.

The `driver` action checks the installed file set and compiles a C11
type assertion for every reachable declaration. It directly links the
767 public functions expected in the pinned build and looks up all
770 names, including the separate OpenSSL constructor. Repeat with
`--encryption` to audit the build linked with libmongocrypt.
This release declares [two deprecated cursor hints](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/src/mongoc/mongoc-cursor.h#L73-L85)
that the tested build does not export. Keep them visible. Calls by
the adapter for bookkeeping receive no coverage credit.

Each linkable function now has at least one modeled call. The
[matrix test](../../../tests/mongodb/contract/test_matrix.py) requires
exactly the two unexported hints to remain outside the checked set.
This counts calls, independently of the verdicts on their behavior.

The [library suite](mongo80/library.py) checks each process-wide
registration in a new process. It tests handler context and stdout
and stderr routing, trace settings, entropy readiness, stream file
errors and contents, and scan callbacks before any socket opens.
The `driver-model --suite library` histories are independent of
the MongoDB profiles. In `coverage --function`, the selection field
distinguishes deployments, local-only calls, unavailable symbols
and open calls. The `localCalls` counts also appear for functions
selected by both kinds of program.

The [command callback suite](interface.md#command-callbacks)
counts a getter only when the plan requires its returned value
inside a specific callback. In `coverage --details`, `calls` counts
top-level API requests and `callbackCalls` counts those nested
observations separately. The declaration total uses their union.
Each enclosing operation still contributes one step.

## Reproduction

From the repository root, use the existing build image. The default check
uses Python's standard library and the image's Snappy and Zstandard shared
libraries for codec checks. It requires neither network access nor a server.
`sources` verifies downloaded files before use and compares a fresh
extraction to the checked-in inventory. The cache is inside
`$CARGO_TARGET_DIR/mongodb-spec`. Only the explicit `--write-inventory`
flag replaces generated metadata. Review any new source pins and resulting
changes before committing. No command generates expected outcomes from a run.

```sh
scripts/mongodb_container.sh
scripts/mongodb_container.sh bash scripts/test_mongodb.sh coverage
scripts/mongodb_container.sh bash scripts/test_mongodb.sh coverage --matrix
scripts/mongodb_container.sh bash scripts/test_mongodb.sh coverage --command update
scripts/mongodb_container.sh bash scripts/test_mongodb.sh coverage --function mongoc_server_description_id
scripts/mongodb_container.sh bash scripts/test_mongodb.sh sources
scripts/mongodb_container.sh bash scripts/test_mongodb.sh sources --offline
scripts/mongodb_container.sh bash scripts/test_mongodb.sh driver
```

### Response streams

The [exhaust suite](interface.md#op_msg-response-streams) checks cursor
batches, awaitable hello and C cursor iteration. OP_MSG step counts are
logical. The per-run `responseStreams` entries distinguish explicit
requests from server-pushed replies for completed stream histories.
Either participant can return control early as allowed by the protocol.
The check does not require a particular number of pushed messages.

### Driver tests without a database

For focused checks, use one private build for several named suites.

```sh
scripts/mongodb_container.sh bash scripts/test_mongodb.sh driver-model --offline \
  --suite uri-settings --also-suite uri-disclosure --also-suite library
```

Each report records `preparationScope`. Private preparation verifies
the inventory, model imports, rulebook, all private registrations
and selected history hashes. The `local` selection also draws from
live histories, so `local` and `all` always compile the full contract.
Use `--case` with one suite. The MongoDB runs and full reference
audit keep their complete checks.

Use `scripts/mongodb_container.sh bash scripts/test_mongodb.sh driver-model --offline --suite driver-runtime`
to check the [loaded C library](interface.md#c-driver-runtime-and-release)
and its process lifetime. Deployment runs that use the C adapter also
record a separate `driverRuntime` preflight with the release, history
name, digest and call count.

Use `driver-model --offline --suite bson-time` to check the four published
ObjectId timestamps, valid and invalid hex lengths and signed date
milliseconds with the actual libbson library. A fifth ObjectId
comes from the MongoDB release deserialization test. The same
selection checks a [full counter cycle and fork behavior](interface.md#generated-objectids-in-libbson).
The 13 programs run locally and require no database. For the [server
interpretations](interface.md#objectid-seconds-in-server-expressions)
use `--suite objectid-seconds`, `--suite calendar`, `--suite date-forms`
and `--suite date-math`.

Use `driver-model --offline --suite log-settings` for the
[structured logging settings](interface.md#local-structured-logging-settings)
with process-local environment inputs and no database connection.

Use `scripts/mongodb_container.sh bash scripts/test_mongodb.sh driver-model --offline --suite all`
to check the local cases and all private peers in one invocation. The
runner compiles the contract once, verifies the entire selected manifest
before building the adapter, then runs each program with fresh client state.
The build uses up to four compiler processes in a private directory.
The linker receives the objects in source order after every file compiles.
Each run builds its own executable.
Each suite retains its own report, history digests and review rules.
Reports include the common preparation time. Use the printed total to
measure the invocation. A failed suite does not suppress later suites.
Exit status 1 denotes a failure and 3 denotes unresolved review only.
The normal target runs still select exactly one target per invocation.

Use `scripts/mongodb_container.sh bash scripts/test_mongodb.sh driver-model --offline --suite uri-parser`
for the [published URI programs](interface.md#local-connection-string-parser).
The parser takes the pinned examples on standard input and creates no
client. Its own report includes the exact case names and history hashes.
[URI sources](inventory/uri_cases.jsonl) list the JSON file, line range,
zero-based index and C runner exclusions for each case. All credentials
in these inputs are public test literals. Do not supply application URIs.
Run the same command with `--suite uri-settings` for the
[option types and state transitions](interface.md#uri-settings-and-copies).
It includes the [option conflict matrix](interface.md#uri-option-conflicts).
For [staleness](interface.md#maximum-lag-across-uri-driver-and-router),
use `run mongodb --offline --suite max-staleness --also-suite request-metadata`.
Both suites work offline without a server or DNS resolution.

Use `--suite socket-calls` to check [socket and stream calls](interface.md#private-socket-and-stream-calls)
on a disposable IPv4 loopback pair. Only the listener's assigned
port can be used. No URI or external database is involved.

Use `--suite tls-streams` for [TLS on the private pair](interface.md#private-tls-streams).
The adapter issues temporary certificates, verifies names and issuers,
tests progress and bounded failure, then removes the files on exit.

Use `run memory --offline --suite pool-settings` for the
[client pool state machine](interface.md#borrowing-and-configuring-pooled-clients).
The idle configuration history also runs in the local suite below.
Use `--suite socket-timeouts` for [read timeout overrides and pool restoration](interface.md#socket-timeout-restoration)
on a private standalone.
Use `--suite topology-snapshots` to check [owned topology descriptions](interface.md#owned-topology-descriptions)
through pool closure. The three-voter case needs persistent storage.
Use `--suite partition-indexes` to check [initial index builds for moveRange](interface.md#initial-index-builds-for-moverange)
including hinted reads on the new owner and recovery on persistent storage.
Use `--suite owner-indexes` for [router builds on two owners](interface.md#index-builds-on-two-owners),
repair in either direction and public C index models.
Use `--suite index-removal` for [ready index removal](interface.md#removing-ready-indexes),
including failed multi-name selections and preservation of the identifier.
Use `--suite index-cleanup` to [remove a partially installed index](interface.md#removing-a-partially-installed-index)
and verify both catalogs after reopening the members.

For quick iteration on C option handling, run
`scripts/mongodb_container.sh bash scripts/test_mongodb.sh driver-model --offline --suite local`.
It reuses registered [settings histories](interface.md#c-settings-and-owned-handles)
that only inspect caller-owned objects and the
[cursor reply cases](interface.md#buffered-client-cursors). It also runs
the [client bulk](interface.md#client-bulk-handle-lifetime) and
[collection bulk](interface.md#collection-bulk-commands) cases
that must fail before server selection.
An unused loopback listener
detects attempted connections, even when there is no application
command event. Exclude discovery and session setup. There is no
database startup. This focused run grants no additional coverage.

Use `run memory --suite modify-options` for the [findAndModify
builder](interface.md#reusable-findandmodify-options). This adds
submission of the same handle across commands and checks the
resulting data, command options and errors.

Use `run memory --suite session-options` for the [session and
transaction options](interface.md#c-session-and-transaction-options).
It includes local getters and replica histories with session setup.
The no-server suite selects only the local histories.

Use `run memory --suite callbacks` for [application-controlled
transaction callbacks](interface.md#application-transaction-callbacks).
This is a replica profile with the real C driver.

The `command_monitoring` directory has six ordinary deployment cases
in `monitored-reads` and ten [peer cases](interface.md#private-monitoring-peers).
Use `driver-model --offline --suite visibility` for the nine redaction
examples and `driver-model --offline --suite concern-events` for the
acknowledgement error and retry. The remaining six source examples
require earlier server versions.

The `command-logging-and-monitoring/monitoring` directory repeats the
read and private peer sources. It also supplies [13 collection write
programs](interface.md#monitored-writes). Run
`run memory --suite monitored-writes` to check their event sequences,
write results and stored effects in isolation.
Use `run memory --suite monitored-batches` for [ping, mixed groups
and unacknowledged bulks](interface.md#monitored-batches).
Use `run memory --suite command-logs` for [structured log
messages](interface.md#structured-command-logs). The adapter reads
the handler's public getters during the callback.
Use `driver-model --offline --suite log-redaction` for the
[14 private redaction checks](interface.md#private-log-redaction).
Five separate [command filter controls](mongo80/server_log_controls.py)
in `server-faults` use the published argument shapes with inert data
and disposable runtime passwords. Only a private test process receives
a probe. The peer scripts stay off the deployment.
Use `run memory --suite discovery-logs` to [observe discovery
without command logging](interface.md#discovery-and-application-logs).
Use `run memory --suite discovery-callbacks` for the
[direct client lifetime](interface.md#direct-discovery-callbacks),
including selection failure when a relay closes the first handshake.

Use `driver-model --offline --suite implicit-reads` for
[implicit retry sessions](interface.md#implicit-retry-sessions).
These five programs check two distinct read error codes and three
read concern settings during a shutdown error.

Use `driver-model --offline --suite metadata` for
[handshake metadata](interface.md#handshake-metadata). This includes
the published two-ping case and open source conflicts about late names,
wrapper versions and duplicate detection. Connection checks use a private socket.

Use `driver-model --offline --suite api` to inspect the initial
handshake and database command helper. The six ping cases also have
independent `api-ping` deployment histories. The four guarded source
cases use only synthetic responses and contribute no deployment credit.

Use `driver-model --offline --suite silent-hints` to inspect
request flags and sections for unacknowledged operations. Use
`run memory --suite silent-hints` for the corresponding
[collection and bulk programs](interface.md#unacknowledged-index-hints).

Run
`python3 tests/mongodb/contract/private_profiles.py --revision <commit> <audit.json>`
from a trusted checkout to compare the private C driver programs in a complete
audit. Add `--json` for the history names, relations and verdicts. The tool reads
the specified revision as data. It uses the local compiler and checks every
selected program against the recorded history digest before pairing it. If an
older program has changed, use a trusted compiler that can still produce it.

The table distinguishes repeated C inputs and identical reply prefixes from a
change of deadline unit. For parser failures it also checks which later calls
appear in a separate handle control. A successful control cannot supply a
missing handle to the original call. Each verdict stays with its own program.

Use `driver-model --offline --suite grid-removal` for the
[GridFS filename removal requests](interface.md#legacy-gridfs-file-handles).
The peer supplies zero, one or three projected ids. Both unordered
deletes must contain canonical arrays. The three-match case
rejects the driver's repeated zero index.
The separate release observer checks all three index strings and
ObjectIds on both requests and both command events. It preserves
the public requirement and does not assign an ordinary array value
to the repeated indices.

Use `driver-model --offline --suite grid-status` for the
[GridFS flush and close status](interface.md#streams-on-open-gridfs-files)
on clean files. Keep the zero-status requirement and the pinned
Boolean return separate. Use `grid-saves` on MongoDB to test clean and
dirty saves and rejected updates through direct and buffered handles.
The `grid-streams` suite checks stream ownership, vector I/O and
persisted data after destruction.

Use `driver-model --offline --suite grid-write` for one full transfer
and three positive short writes. Use `run memory --suite grid-partial`
for [source and destination errors](interface.md#partial-transfers-on-caller-streams)
after a prefix. The adapter uses bounded memory for these caller streams.
Use `run mongodb --suite grid-blocks --offline` to check
[short writes at different offsets](interface.md#successful-short-writes-on-a-stored-file)
against real stored data, including an independent full read.
Use `run memory --suite grid-rejection` to [reject inserts with a validator](interface.md#rejected-gridfs-inserts)
and verify surviving chunks. Use `driver-model --offline --suite grid-reject`
for the copy loop's error handling on a private peer.
Use `run mongodb --suite grid-abort --offline` for the same distinction
on persisted uploads, including the caller's position and chunk counts.

Use `driver-model --offline --suite error-api` for the
[legacy and current write error domains](interface.md#error-api-selection)
on a private peer. Use `run memory --suite client-errors` for the
direct client setters and failed database commands.

Use `driver-model --offline --suite write-errors` for raw collection
write failures. Run `run memory --suite merge-collision` for the
[database cursor and duplicate details](interface.md#raw-write-error-documents).

Use `driver-model --offline --suite bulk-errors` for the three
[client bulk error scripts](interface.md#client-bulk-error-programs).
Run `run memory --suite bulk-errors` for the independent deployment
cases. The scripts are isolated from every database.

Use `driver-model --offline --suite count` for the [estimated count
error cases](interface.md#estimated-counts-and-session-projections).
The peer expects exactly one request. It sends a command error or
closes the socket before replying. Retries are disabled.

Use `driver-model --offline --suite commit` for the [session-capable
peer](interface.md#commit-results-from-a-synthetic-peer). These cases
exercise retry decisions when the peer returns a commit error. Run
`--case commit_nested`, `--case commit_unknown_nested` or
`--case commit_transient_nested` to isolate the three nested command
deadlines. These programs need no database deployment.

After the driver build, run the [batch model](interface.md#c-driver-batch-splitting)
against a private synthetic endpoint. The focused command exercises
one passing count boundary. The full command also exercises the
open ordered-write issue and currently exits 1.

```sh
scripts/mongodb_container.sh bash scripts/test_mongodb.sh driver-model --offline --case count_100001
scripts/mongodb_container.sh bash scripts/test_mongodb.sh driver-model --offline
```

Use `driver-model --offline --suite exhaust` for the
[stream peer](interface.md#c-driver-stream-peer). Select
`--case exhaust_turns_101` to exercise both push and handback.
The full suite includes the open initial find flag issue and
currently exits 1. The two peer suites issue separate reports.

The peer has no upstream server. The driver, adapter and script run
locally. The report under `mongodb-spec/reports/driver-model` records
the cases, digests and failures. Rules marked `"witness":"driver-model"`
require a case in this profile. The checker rejects them in deployment
plans. `coverage` lists them under `driverModel`, outside all database
totals. A client issue cannot grant or revoke a server witness.

For the audited Rust implementation tests run
`scripts/mongodb_container.sh bash scripts/test_mongodb.sh units`.
It selects the [reviewed names](../../../tests/mongodb/contract/rust_units.txt)
with libtest's exact filter in offline mode. It covers paired routing,
cursor results and index changes. Pass one or more names from that list
to narrow the run. Review the test body before adding a new entry.
The command rejects unknown names, missing tests and ignored tests.
These checks carry no interface conformance credit.
For Rust formatting, Clippy and the production server build use `native`.
The [tools](../../../tests/mongodb/contract/) keep the source extractor,
model checks and target adapters separate.

### Reading operator coverage

Run `scripts/mongodb_container.sh bash scripts/test_mongodb.sh coverage --operator '$max'`
to see expression, accumulator, update and window uses. Use
`--operator 'update $max'` to select one. The report includes a
representative history and one-based step per outcome, the source
declaration, typed references and rule citations on the same step.
`coverage --details` includes the whole table under `operatorUsage`.

The [aggregation stage index](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/includes/extracts-agg-stages.yaml#L253-L280)
lists three search stages without corresponding pipeline directives.
Keep their declarations empty. For each one, `stageDescription` records
the sentence that calls it a stage. `stageCitations` requires a rule
on that input to cite both this sentence and the typed index entry.
Preserve the separate expression directive for `$vectorSearch` with a
rejection test. The aggregation interface page indexes four commands
tested [together](interface.md#standard-views). The [Atlas logging
instructions](https://www.mongodb.com/docs/v8.0/reference/operator/aggregation/queryStats/toggle-logging/)
describe a deployment setting. The [logging programs](interface.md#sampled-query-statistics-and-logs)
use their redaction and record examples with the component levels in
the published MongoDB server test. Run `--suite query-stats-live` for
the sample store, cursor accounting and all six logging modes.

The [syntax walk](../../../tests/mongodb/contract/operator_usage.py)
reads contract inputs and required or optional command-started events.
It counts a role at most once per input even if it appears many times.
Positional paths, query selectors, projections, modifiers, update
pipelines, group and bucket reductions, window outputs, and nested
pipeline branches use separate contexts. It skips literal payloads,
inserted data, replies, explain wrappers, opaque arguments and contexts
outside this walk. Empty results can satisfy an input example. A rule
cited on the same step may address only one option. The report helps
identify missing cases and cannot certify correctness.

Use `--suite operator-constraints` for
[paired operator rejections](interface.md#operator-rejection-checks).
The reference report's `commandEvidence.operators.constraints` requires
the named operator in both the control and rejection and full completion
of the BSON and C histories. It lists forms without pairs separately.
The syntax walk also distinguishes command failures from item errors.

Two pages serve other purposes. The aggregation interface page indexes
four commands. The query statistics logging page describes an Atlas
console procedure. The extractor verifies their scope and leaves both
out of the typed operator totals. The manual labels `$vectorSearch` as
an expression in the declaration and a pipeline stage in the index and
body. The two rows remain distinct. Hosted query tests require rejection
on an unconfigured self-managed replica and give no hosted success credit.

### Option pairs

Run `coverage --command profile` or `coverage --command getDefaultRWConcern`
and inspect `optionEvidence`. The [checker](../../../tests/mongodb/contract/option_evidence.py)
counts one path per command. It retains both source lines for the
repeated `createUser.digestPassword` row. The [matrix](coverage.md#command-obligations)
gives the structural counts. The full MongoDB report adds measured
results under `commandEvidence.optionEvidence`.

| Evidence | Requirement |
| --- | --- |
| `accepted` | The request supplies the option in its documented form and requires a successful command envelope. |
| `typedOnError` | The supplied value has a documented type and the command must fail. The failure can concern any field. |
| `invalidType` | The request explicitly marks this path as the single wrong type. The field checker rejects the value and the command must fail. |
| `typePair` | A positive control and an explicit type rejection differ only at this option. |
| `valuePair` | Both values satisfy the manual type check. One command must succeed and the other must fail. Only this option differs. |
| `forwardedType` | MongoDB must pass the mistyped Search definition field to the peer and return its scripted error. |
| `forwardedPair` | Only that inner field differs from a valid request with a scripted success. Both exchange checks must pass. |
| `cleanExit` | For shutdown the stream must close and the private process must exit with status zero. |
| `exitPair` | Only the malformed shutdown option changes. Require a command error and a separate clean exit. |
| `bsonTypes` | For an unrestricted field, count the supplied literal types on success or clean exit. Two types may come from different histories. |

A pair requires two supplied values in the same history and deployment.
Check exact BSON order, integer widths, double bits, document sequence
framing and member selection. At a repeated path require one changed
array member. Assign a nested difference to the most specific eligible
option. The two dynamic forms have [specific value controls](interface.md#dynamic-option-values).
Other dynamic keys, omitted fields, concurrent, polling and restart
steps and controls that require write errors are excluded. A synchronous
change to a live index build may pair with another on the same primary.
No worker, client switch or voter transition participates in that pair.
Shutdown exit pairs have their own totals outside ordinary command
acceptance. Search service exchanges have separate controls as well.
Count forwarded errors separately from `invalidType`, `typePair`
and `paired`. An explicit command rejection may also be an operator test.
The two positions can occur in either order. A control can recur.
The totals count distinct paths in each category, which may overlap.
For each path the first passing `example` identifies one witness
when available. All attempts without credit are retained under
`uncredited`, including when another value at the same path passed.
For a pair, `step` is the expected rejection, `control` the expected
success, and `positions` lists which of them did not earn credit.
Use the suite report to tell a failed command from a missing verdict.
The positions count attempts. A single failed request can belong
to more than one pair.

Use `--suite bson-option-values` for [additional comment types](interface.md#unrestricted-bson-options).
The coverage and audit outputs count accepted literal types on each
unrestricted field across all selected histories.

Use `--suite dynamic-option-values` for the [dynamic parameter name and inline filter](interface.md#dynamic-option-values)
with wire and C command controls.

Use `--suite rotation-option-types` to check [string options on rotation](interface.md#log-and-certificate-rotation-options)
on private file and TLS deployments.

Use `--suite account-option-types` for [account option types](interface.md#account-option-types)
on disposable standalone databases with redacted C events.

Use `--suite sampling-option-types` for [sampling and compaction](interface.md#sampling-and-compaction-options)
with catalog observations on an isolated member and sampling through a router.

Use `--suite operation-option-types` for [live operation options](interface.md#live-operation-controls)
on the private primary, three voters and disposable standalones.

Use `--suite admin-option-types` for [administrative options](interface.md#administrative-option-controls)
on fresh single members, including a real replica configuration change.

Use `--suite search-option-types` to check [local Search fields and forwarding](interface.md#search-option-validation-and-forwarding)
across create, update and drop on a private scripted service.

Use `--suite registration-option-types` for [shard and database registration](interface.md#shard-registration-and-catalog-changes),
zone membership, key refinement and chunk merge controls.

Use `--suite recipient-option-types` for [collection transfer and consolidation](interface.md#explicit-collection-recipients).
Each positive command has a documented five-minute minimum.

Use `--suite move-option-types` for [two-shard transfer checks](interface.md#chunk-and-range-transfer-options).
Check the exact chunk map, member contents and subsequent writes.

Use `--suite range-option-types` for [zone and chunk controls](interface.md#zone-and-chunk-option-types)
on one shard, including both split medians and a stored tag readback.

Use `--suite route-option-types` to check [router option types](interface.md#router-option-types),
catalog transitions, retained identities and both balancer modes.

Use `--suite map-option-types` for the [map-reduce constraints](interface.md#map-reduce).
Test the strict function signatures, null finalizer, inline selection
and stored output through the wire and simple C command.

Use `--suite diagnostic-option-types` for [diagnostic commands](interface.md#diagnostic-option-types).
Compare public statistics, lookup scopes, catalog identities,
hypothetical writes and profiling state around invalid requests.

Use `--suite capped-option-types` for [cursor and capped collection options](interface.md#cursor-and-capped-collection-option-types).
These cases keep the handle live across a rejected request and
check catalog state before and after cloning or conversion.

Use `--suite shape-option-types` for [plan-cache and query settings options](interface.md#plan-cache-and-query-settings-option-types).
The checks compare unaffected filters, settings inventory, application
to later queries and cleanup.

Use `--suite identity-option-types` for [role and user options](interface.md#role-and-user-option-types).
These controls check public metadata, redaction, role inheritance,
privilege replacement and user identity in disposable databases.

Use `--suite catalog-option-types` for [collection and database options](interface.md#collection-and-database-option-types).
It covers creation, filtered discovery, same-database renames
and removal in separate private databases.

Use `--suite index-option-types` to check [all index option rows](interface.md#index-command-option-types)
in `createIndexes`, `listIndexes` and `dropIndexes` and inspect
the stored definitions after each request.

Run `--suite read-option-types` to exercise [all read option rows](interface.md#read-command-option-types)
in `find`, `aggregate`, `count` and `distinct` on the wire and with
monitored C database commands. Use `--suite write-option-types`
for [all write option rows](interface.md#write-command-option-types)
in `insert`, `update`, `delete`, `findAndModify` and `bulkWrite`.
Each write attempt has its own readback. Run `--suite write-option-boundaries`
for [the numeric delete limits, document sequences and encryption topology controls](interface.md#write-parser-and-topology-boundaries).

An example identifies the history, profile, rejection step and control
step for a pair. No request values are copied into this report.
The offline view lists only planned positions. A live pair receives
credit only when both positions pass every scheduled copy of the
history. State can change between two requests. Establishing the
cause of a rejection, its specific code and postconditions requires
the corresponding source-backed rule and transition tests.

### Reading field coverage

The [field ledger](mongo80/fields.py) distinguishes a command's main
argument, argument forms, request fields, result rows and unresolved entries. It uses
the manual syntax to resolve nested shapes. For example, [update](https://www.mongodb.com/docs/v8.0/reference/command/update/)
places `sort` inside each member of `updates`. The ledger records
`updates[].sort`. An occurrence means an input supplied that path.
This includes required fields and counts repeated array members. The
offline gate checks supported type labels on positive requests. A single
occurrence cannot establish defaults, limits, invalid forms or effects.
The per-row `typeChecked` flag requires at least one ordinary occurrence
and a known type result for each occurrence. For example,
[`dbStats.freeStorage`](https://www.mongodb.com/docs/v8.0/reference/command/dbStats/)
uses the zero and one forms and range endpoints use shard-key documents.
The checks track modeled inputs. They cannot establish that other forms
are illegal. An `any` comment accepts every supported BSON type.

Direct includes with recognized field tables retain the command page
line, included file, header position and original cell. The ledger
requires an explicit interpretation for each such table. It places
authentication restrictions under each array element and search
definition fields under their respective create and update paths.
The [shard key page](https://www.mongodb.com/docs/v8.0/reference/command/analyzeShardKey/)
describes the shell helper. Its five parameters stay separate from
wire fields. The [8.0.38 declaration](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/src/mongo/s/analyze_shard_key_cmd.idl#L306-L354)
supplies the raw command signature. The three included result tables
have their own prefixes.
The result prototype resolves the spelling of `monotonicity.type`.
The [syntax ledger](mongo80/syntax.py) separately checks the 41 active
pages without a recognized field table. It locates the first command
document in a `runCommand` or `adminCommand` call and checks selected
additional symbols at reviewed source lines. Three pages lack a manual
template. The `alternate` list uses five forms from the applyOps
request declaration, X.509 conversation and 8.0 caller identification
test. Each entry names a separate source, line and rule. The wire
check for `whatsmyuri` compares `you` with the local TCP endpoint
before using it as a `currentOp` filter. The C driver checks its
address format independently. The `filemd5` argument accepts the
integer example in the release test alongside the manual ObjectId.
The ledger includes the argument itself, array members and
parents of nested fields. A literal in an example supplies one positive
form. Rejecting every other form would require additional evidence.
Use `coverage --command collMod` to inspect bindings. The separate
`release` entry follows the declaration's chains, arrays and variants.
Each named path carries declaration lines and type expressions.
References resolve by `symbol` in [declarations.jsonl](inventory/declarations.jsonl).
A `manual` decision means that no direct IDL binding was identified.
`request` denotes a named request structure. The `options` decision
for `getParameter` covers only its object argument. Generic arguments
and replies are represented once, outside the per-command totals.
The spelling of enum literals such as `off` must survive YAML parsing.
Defaults and validator bounds retain their source spelling. A callback
name identifies a constraint that needs independent semantic evidence.

Each release path has a `domain` entry that counts individual values.
An array field contributes once for its list and a nested field once
per supplied member. The [type checker](mongo80/idl_inputs.py) follows
the declared BSON forms, array elements, variant alternatives, binary
subtypes, enum values and literal bounds. Symbolic inputs use the
declared environment and earlier bindings only. An unknown shape fails
the audit. Struct checks here concern the outer object. A match on a
shared path may satisfy any listed definition. It does not establish
consistency across a whole variant. Each `callbacks` entry identifies
a [named constraint](mongo80/idl_callbacks.py) with its own pinned
evidence. An unmodeled value or callback remains `custom`, as does
an unmodeled serializer for a field declared `any`. The `ignored`
count includes values explicitly set aside by a declaration.

An outside value needs a required command error or a reviewed
alternative. `rejectionSites` records the request and occurrence
without attributing the command error to that field. For the scalar
`$audit` case on the private shard member, the common request
declaration and the generic argument structure differ. Require the
independent type error check and record the alternate rule in
`otherDeclaration`. See [the two predicates](mongo80/shared_arguments.py).

A path counts at most once per request, even inside an array. `success`
requires an example with a successful command envelope, which can
include item errors. `other` covers any remaining supplied path.
`absent` means no raw example. These labels measure input presence.
They give no credit for a particular variant, the effect of a field,
an omitted default or a release validation result. Include every
branch in the definition list when variants share a path.
Keep the supplemental
counts separate from table totals. Additional prose, nested includes,
overloads and pages that also have field tables still need review.

A raw rejection case may mark one deliberately malformed field path
with `invalid_type`. The label must have a known type and one actual
mismatch. A missing, well-typed or unclassified value fails the gate.
All other fields retain the usual type checks. The ledger reports the
bad input separately in `invalidOccurrences` and excludes it from the
ordinary occurrence and type coverage counts.

The `firstArgument` entry under `coverage --command NAME` identifies
the evidence for the first BSON element on every current command page.
Use the table when it has an argument cell, otherwise the reviewed
manual template or alternate syntax. When the table covers only
other fields, the supplement pins the literal line. The release
[analyzeShardKey declaration](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/src/mongo/s/analyze_shard_key_cmd.idl#L306-L313)
and [getShardMap topology test](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/libs/discover_topology.js#L30-L45)
provide two wire forms omitted from the shell examples.

The audit reads the actual first key, including the ten alternate
spellings and the two older OP_MSG member greetings. A type check
on the canonical name alone could miss an alias. Counts separate
required outcomes and deliberately malformed requests. A second
check uses the release's namespace mode, command type, request
structure or object options. For collection names and UUIDs see
the [release IDL tests](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/src/mongo/idl/idl_test.cpp#L3210-L3382).
Collectionless aggregate and metadata checks identify the integer
one separately. A documented example establishes the included form.
It does not preclude other values or imply that the command acted on
all its options.

Reviewed bindings retain the original cell and cite the relevant syntax.
The [usersInfo argument table](https://www.mongodb.com/docs/v8.0/reference/command/usersInfo/)
describes five forms of the same argument. The [currentOp filter](https://www.mongodb.com/docs/v8.0/reference/command/currentOp/)
is a predicate at the top level. Only fields selected from the cited
examples count toward it. The [getClusterParameter syntax](https://www.mongodb.com/docs/v8.0/reference/command/getClusterParameter/)
places the selector in the command argument. The [addShardToZone declaration
and syntax](https://www.mongodb.com/docs/v8.0/reference/command/addShardToZone/)
determine the spelling used for that argument. Its table has a lower-case
`t` in the middle of the name.

When a table abbreviates the allowed forms, the ledger preserves the
label and attaches an effective type with a rule ID. For example, the
[bulkWrite description](https://www.mongodb.com/docs/v8.0/reference/command/bulkWrite/)
permits an update pipeline despite a table label of document. The review
is keyed to the original source line, field path and label. A change to
any of those inputs invalidates the review.

`coverage --details` includes the complete field ledger, links from
operator pages to rules and occurrences of known C parser keys. Some
pages lack field tables. Some operators have multiple roles. A cited page
can supply context without every operator on it having a witness.
The [operator notices](coverage.md#operator-notices-and-uncited-pages)
retain every uncited page and selected scope and deprecation statements.
The search page describes an Atlas Search index. Other search pages
explicitly restrict use to Atlas. Keep those statements distinct. The
aggregation command index supplies the collection and view examples
in `summary.commands` and `client.summary`. The Atlas logging procedure
describes a user interface setting. Its examples also supply field and
redaction requirements for independent server checks.
The inventory covers `reference/operator/`, `reference/expression/`
and `reference/mql/window-functions/`. For example, the [expression](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/expression/sum.txt)
and [window function](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/mql/window-functions/sum.txt)
for `$sum` each need a separate rule from the group accumulator.
Cross-references count explicit roles in MQL index pages and selected
shared tables. Untyped mentions, indirect aliases and other includes
still require review. A missing index reference does not imply removal.

The `matrix` object in that output links commands to declarations, profiles,
reply categories, command-started events and open option paths. It lists
all extracted public C declarations and their explicitly modeled calls.
It counts optional events separately from required ones. Local validation
can produce a C call without sending a command. `coverage --matrix`
renders a Markdown summary from those inputs. Refresh `coverage.md` at
review checkpoints and use its digest to identify the source snapshot.

### Reply conditions

Read `scope` on each non-required path in `release.replies`,
`declarations.genericReplies` and the result rows' `replyBindings`.
The [reply cases](mongo80/reply_scope.py) identify the applicable
request, the limit of the check and a rule with source citations.
The coverage audit requires that rule on a successful wire predicate
with the stated condition. Children of a forbidden object refer to
the parent check and receive zero observations. For example, a
single `find` cursor excludes the multiple-consumer array. Only an
actual exchange can demonstrate the shape of its individual cursors.

The following selections exercise the conditional fields in the
default histories and in the separate member discovery fixture.

```sh
scripts/mongodb_container.sh --staged bash scripts/test_mongodb.sh run mongodb --offline --suite reply-conditions
scripts/mongodb_container.sh --staged bash scripts/test_mongodb.sh run mongodb --offline --suite member-discovery
scripts/mongodb_container.sh --staged bash scripts/test_mongodb.sh run mongodb --offline --suite await-commit
scripts/mongodb_container.sh --staged bash scripts/test_mongodb.sh run mongodb --offline --suite partition-source
```

After the primary predicate succeeds, `optionalReplies` records how
many eligible parent documents were checked and how many supplied
the field. Never retain field values. Ignore intermediate polls,
failed responses and secondary interpretations. An empty lock queue
has zero eligible parents. A queue entry without a conversion target
has one parent and zero occurrences. Each successful exchange checks
two consumers. The [reference audit](validation/README.md) verifies
the sites before reporting totals. Neither presence nor omission in
a run can make an optional field mandatory.

## Checking a target

Use `--suite field-paths` for [dotted selectors and expressions](interface.md#state-transitions).
This selection pairs finds and aggregation matches, checks selected
paths before and after building an index, and monitors C cursors.
Use `--suite quantile-ranks` for [discrete ranks and empty samples](interface.md#medians-and-percentiles)
in projections, small groups, windows and monitored C cursors.
Run `--suite quantiles` separately for endpoint checks, including
all-negative and zero maxima.

Use `--suite spherical-geometry` for [great-circle arcs and regions](interface.md#great-circle-arcs-and-regions),
including lines, multipart objects, holes, indexed writes and malformed polygons.
Use `--suite multikey-joins` for [array and nested join keys](interface.md#multikey-equality-joins),
including both index directions, correlated subpipelines and a
release example with different indexed and unindexed matches.
Use `--suite expression-selectors` for [expressions in selectors](interface.md#expressions-in-selectors),
including command bindings, whole operands, truth conversion and
the state after ordered item failures.
Use `--suite compound-comparisons` for [BSON comparisons](interface.md#comparing-compound-values),
including mixed membership lists, BSON endpoints, old binary subtypes
and the difference between query candidates and whole expression values.
Use `--suite array-sort` for [array sort keys](interface.md#array-sort-keys),
including compound keys, position selection and parallel array errors.
Use `--suite project-paths` for [nested projection](interface.md#projecting-nested-fields),
including updates, identifier handling, numeric names and path collisions.
Use `--suite write-paths` for [numeric update paths](interface.md#writing-numeric-paths),
index errors, post-error validation and ordered write counts.
Use `--suite hashed-keys` for [published BSON key vectors](interface.md#published-index-keys),
`--suite ranges` for split and merge boundaries and `--suite search-service`
for forwarding definitions to a scripted management peer.

Use `--suite buckets` for [interval partitions](interface.md#interval-partitions),
including uneven cuts, repeated keys, array ordering, typed endpoints
and input order in automatic bucket accumulators. It also exercises
all 13 [preferred series](interface.md#preferred-numbers).
Separate member checks for twelve decimal series apply the release
double tolerance while requiring identical shared endpoints. Run
`--suite operator-constraints` for invalid grouping values.
Use `--suite binary` for [binary conversion](interface.md#binary-conversions)
with generic, UUID and user-defined bytes. Use `--suite operator-constraints`
for paired raw and C checks on malformed text, fixed sizes, restricted
subtypes, and target documents computed from fields.

Use `--suite conversions` for [finite rounding](interface.md#finite-floating-point-conversions),
special numbers, field-selected targets and fallback expressions.
The `operator-constraints` selection pairs malformed text and out-of-range
numbers with successful controls using both the wire and C driver.

For scalar BSON numbers, run the [arithmetic](interface.md#numeric-expressions)
selection with `--suite numeric` and the [comparison](interface.md#numeric-comparisons)
selection with `--suite numeric-order`. The second suite keeps
numeric equivalence separate from stored representation, exercises
both natural scans and hinted indexes, and checks real C cursors.
The [reductions](interface.md#numeric-reductions) selection runs with
`--suite reductions`. It pairs mixed numeric groups, array folds and
sliding windows with C driver cursor and input readback checks.
For the disputed removable sum width, the command and C cursor each
score two complete row predictions on the same decoded response.
The independent public comparison earns no primary witness credit.
The fixed readback also runs after a failed comparison. The C maintenance
batch likewise retains later stop and catalog checks after an unsuccessful
restart. These exceptions require exact agreement with the scheduled
program. They do not permit continuation after transport or parsing errors.

Choose **one target** per invocation. Each run compiles expectations
before it opens a connection. The controller starts a fresh loopback-only
deployment for each required profile, one at a time.
No external endpoint, expected-output file or other report can be supplied.
The controller tears down its processes and data directory when the run ends.

```sh
# Iterate on a focused case, then run the broader development checks.
scripts/mongodb_container.sh bash scripts/test_mongodb.sh run memory --suite fast
# Run all memory cases, including the timed workloads and background cleanup.
scripts/mongodb_container.sh bash scripts/test_mongodb.sh run memory
scripts/mongodb_container.sh bash scripts/test_mongodb.sh run memory --case cursor-lifetime
scripts/mongodb_container.sh bash scripts/test_mongodb.sh run memory --suite wire
scripts/mongodb_container.sh bash scripts/test_mongodb.sh run memory --suite compression
scripts/mongodb_container.sh bash scripts/test_mongodb.sh run memory --suite legacy-handshake
scripts/mongodb_container.sh bash scripts/test_mongodb.sh run memory --suite descriptions
scripts/mongodb_container.sh bash scripts/test_mongodb.sh run memory --suite client-lifetime
scripts/mongodb_container.sh bash scripts/test_mongodb.sh run memory --suite boundaries
scripts/mongodb_container.sh bash scripts/test_mongodb.sh run memory --suite client
scripts/mongodb_container.sh bash scripts/test_mongodb.sh run memory --suite catalog
scripts/mongodb_container.sh bash scripts/test_mongodb.sh run memory --suite schema
scripts/mongodb_container.sh bash scripts/test_mongodb.sh run memory --suite text-search
scripts/mongodb_container.sh bash scripts/test_mongodb.sh run memory --suite scripting
scripts/mongodb_container.sh bash scripts/test_mongodb.sh run memory --suite no-scripting
scripts/mongodb_container.sh bash scripts/test_mongodb.sh run memory --suite map-reduce
scripts/mongodb_container.sh bash scripts/test_mongodb.sh run memory --suite regions
scripts/mongodb_container.sh bash scripts/test_mongodb.sh run memory --suite search-indexes
scripts/mongodb_container.sh bash scripts/test_mongodb.sh run memory --suite search-stages
scripts/mongodb_container.sh bash scripts/test_mongodb.sh run memory --suite cluster-catalog
scripts/mongodb_container.sh bash scripts/test_mongodb.sh run memory --suite query-analyzer
scripts/mongodb_container.sh bash scripts/test_mongodb.sh run memory --suite query-stats
scripts/mongodb_container.sh bash scripts/test_mongodb.sh run memory --suite driver-operators
scripts/mongodb_container.sh bash scripts/test_mongodb.sh run memory --suite maintenance
scripts/mongodb_container.sh bash scripts/test_mongodb.sh run memory --suite index-quorum
scripts/mongodb_container.sh bash scripts/test_mongodb.sh run durable --suite voters --offline
scripts/mongodb_container.sh bash scripts/test_mongodb.sh run durable --suite live-quorum --offline
scripts/mongodb_container.sh bash scripts/test_mongodb.sh run memory --suite gridfs --offline
scripts/mongodb_container.sh bash scripts/test_mongodb.sh run memory --suite grid-copy --offline
scripts/mongodb_container.sh bash scripts/test_mongodb.sh run memory --suite grid-files --offline
scripts/mongodb_container.sh bash scripts/test_mongodb.sh run memory --suite grid-edits --offline
scripts/mongodb_container.sh bash scripts/test_mongodb.sh run memory --suite grid-streams --offline
scripts/mongodb_container.sh bash scripts/test_mongodb.sh run mongodb --suite grid-saves --offline
scripts/mongodb_container.sh bash scripts/test_mongodb.sh run memory --suite grid-partial --offline
scripts/mongodb_container.sh bash scripts/test_mongodb.sh run mongodb --suite grid-blocks --offline
scripts/mongodb_container.sh bash scripts/test_mongodb.sh run memory --suite grid-rejection --offline
scripts/mongodb_container.sh bash scripts/test_mongodb.sh run mongodb --suite grid-abort --offline
scripts/mongodb_container.sh bash scripts/test_mongodb.sh run memory --suite grid-ids --offline
scripts/mongodb_container.sh bash scripts/test_mongodb.sh run memory --suite grid-retries --offline
scripts/mongodb_container.sh bash scripts/test_mongodb.sh run memory --suite node-admin --offline
scripts/mongodb_container.sh bash scripts/test_mongodb.sh run memory --suite log-rotation --offline
scripts/mongodb_container.sh bash scripts/test_mongodb.sh run memory --suite log-diagnostics --offline
scripts/mongodb_container.sh bash scripts/test_mongodb.sh run memory --suite certificates --offline
scripts/mongodb_container.sh bash scripts/test_mongodb.sh run durable --suite shutdown --offline
scripts/mongodb_container.sh bash scripts/test_mongodb.sh run memory --suite audit --offline
scripts/mongodb_container.sh bash scripts/test_mongodb.sh run memory --suite time-series --offline
scripts/mongodb_container.sh bash scripts/test_mongodb.sh run memory --suite clustered --offline
scripts/mongodb_container.sh bash scripts/test_mongodb.sh run memory --suite collection-management --offline
scripts/mongodb_container.sh bash scripts/test_mongodb.sh run memory --suite wildcards --offline
scripts/mongodb_container.sh bash scripts/test_mongodb.sh run memory --suite engine-options --offline
scripts/mongodb_container.sh bash scripts/test_mongodb.sh run memory --suite renames --offline
scripts/mongodb_container.sh bash scripts/test_mongodb.sh run memory --suite inspection --offline
scripts/mongodb_container.sh bash scripts/test_mongodb.sh run memory --suite router-options --offline
scripts/mongodb_container.sh bash scripts/test_mongodb.sh run memory --suite encrypted-metadata --offline
scripts/mongodb_container.sh bash scripts/test_mongodb.sh run memory --suite logout --offline
scripts/mongodb_container.sh bash scripts/test_mongodb.sh run memory --suite x509 --offline
scripts/mongodb_container.sh bash scripts/test_mongodb.sh run memory --suite internal-info --offline
scripts/mongodb_container.sh bash scripts/test_mongodb.sh run memory --suite address-rules --offline
scripts/mongodb_container.sh bash scripts/test_mongodb.sh run memory --suite shard-analysis
scripts/mongodb_container.sh bash scripts/test_mongodb.sh run memory --suite restricted-admin --offline
scripts/mongodb_container.sh bash scripts/test_mongodb.sh run memory --suite index-conversion --offline
scripts/mongodb_container.sh bash scripts/test_mongodb.sh run memory --suite identity-options --offline
scripts/mongodb_container.sh bash scripts/test_mongodb.sh run memory --suite status-options --offline
scripts/mongodb_container.sh bash scripts/test_mongodb.sh run memory --suite ttl-removal --offline
scripts/mongodb_container.sh bash scripts/test_mongodb.sh run memory --suite series-routing --offline
scripts/mongodb_container.sh bash scripts/test_mongodb.sh run memory --suite query-samples
scripts/mongodb_container.sh bash scripts/test_mongodb.sh run memory --suite proximity
scripts/mongodb_container.sh bash scripts/test_mongodb.sh run memory --suite capped
scripts/mongodb_container.sh bash scripts/test_mongodb.sh run memory --suite tail
scripts/mongodb_container.sh bash scripts/test_mongodb.sh run memory --suite reads
scripts/mongodb_container.sh bash scripts/test_mongodb.sh run memory --suite projection
scripts/mongodb_container.sh bash scripts/test_mongodb.sh run memory --suite cursors
scripts/mongodb_container.sh bash scripts/test_mongodb.sh run memory --suite cursor-replies
scripts/mongodb_container.sh bash scripts/test_mongodb.sh run memory --suite collation
scripts/mongodb_container.sh bash scripts/test_mongodb.sh run memory --suite bulk
scripts/mongodb_container.sh bash scripts/test_mongodb.sh run memory --suite bulk-options
scripts/mongodb_container.sh bash scripts/test_mongodb.sh run memory --suite bulk-handles
scripts/mongodb_container.sh bash scripts/test_mongodb.sh run memory --suite collection-bulk
scripts/mongodb_container.sh bash scripts/test_mongodb.sh run memory --suite published-bulk
scripts/mongodb_container.sh bash scripts/test_mongodb.sh run memory --suite published-reads
scripts/mongodb_container.sh bash scripts/test_mongodb.sh run memory --suite stored-keys
scripts/mongodb_container.sh bash scripts/test_mongodb.sh run memory --suite published-updates
scripts/mongodb_container.sh bash scripts/test_mongodb.sh run memory --suite preferred-outputs
scripts/mongodb_container.sh bash scripts/test_mongodb.sh run memory --suite bulk-api
scripts/mongodb_container.sh bash scripts/test_mongodb.sh run memory --suite output
scripts/mongodb_container.sh bash scripts/test_mongodb.sh run memory --suite merge
scripts/mongodb_container.sh bash scripts/test_mongodb.sh run memory --suite crud-options
scripts/mongodb_container.sh bash scripts/test_mongodb.sh run memory --suite date-updates
scripts/mongodb_container.sh bash scripts/test_mongodb.sh run memory --suite bitwise
scripts/mongodb_container.sh bash scripts/test_mongodb.sh run memory --suite index-options
scripts/mongodb_container.sh bash scripts/test_mongodb.sh run memory --suite collection-api
scripts/mongodb_container.sh bash scripts/test_mongodb.sh run memory --suite database-api
scripts/mongodb_container.sh bash scripts/test_mongodb.sh run memory --suite index-conditions
scripts/mongodb_container.sh bash scripts/test_mongodb.sh run memory --suite views
scripts/mongodb_container.sh bash scripts/test_mongodb.sh run memory --suite facet
scripts/mongodb_container.sh bash scripts/test_mongodb.sh run memory --suite buckets
scripts/mongodb_container.sh bash scripts/test_mongodb.sh run memory --suite array-expressions
scripts/mongodb_container.sh bash scripts/test_mongodb.sh run memory --suite object-expressions
scripts/mongodb_container.sh bash scripts/test_mongodb.sh run memory --suite numeric
scripts/mongodb_container.sh bash scripts/test_mongodb.sh run memory --suite text-units
scripts/mongodb_container.sh bash scripts/test_mongodb.sh run memory --suite strings
scripts/mongodb_container.sh bash scripts/test_mongodb.sh run memory --suite patterns
scripts/mongodb_container.sh bash scripts/test_mongodb.sh run memory --suite bson-decimal
scripts/mongodb_container.sh bash scripts/test_mongodb.sh run memory --suite bson-values --offline
scripts/mongodb_container.sh bash scripts/test_mongodb.sh run durable --suite bson-values --offline
scripts/mongodb_container.sh bash scripts/test_mongodb.sh run memory --suite conversions
scripts/mongodb_container.sh bash scripts/test_mongodb.sh run memory --suite binary
scripts/mongodb_container.sh bash scripts/test_mongodb.sh run memory --suite calendar
scripts/mongodb_container.sh bash scripts/test_mongodb.sh run memory --suite date-forms
scripts/mongodb_container.sh bash scripts/test_mongodb.sh run memory --suite date-math
scripts/mongodb_container.sh bash scripts/test_mongodb.sh run memory --suite reductions
scripts/mongodb_container.sh bash scripts/test_mongodb.sh run memory --suite series
scripts/mongodb_container.sh bash scripts/test_mongodb.sh run memory --suite gaps
scripts/mongodb_container.sh bash scripts/test_mongodb.sh run memory --suite quantiles
scripts/mongodb_container.sh bash scripts/test_mongodb.sh run memory --suite graph
scripts/mongodb_container.sh bash scripts/test_mongodb.sh run memory --suite redaction
scripts/mongodb_container.sh bash scripts/test_mongodb.sh run memory --suite sampling
scripts/mongodb_container.sh bash scripts/test_mongodb.sh run memory --suite angles
scripts/mongodb_container.sh bash scripts/test_mongodb.sh run memory --suite hashed-keys
scripts/mongodb_container.sh bash scripts/test_mongodb.sh run memory --suite fusion
scripts/mongodb_container.sh bash scripts/test_mongodb.sh run durable --suite bson-decimal
scripts/mongodb_container.sh bash scripts/test_mongodb.sh run memory --suite windows
scripts/mongodb_container.sh bash scripts/test_mongodb.sh run memory --suite joins
scripts/mongodb_container.sh bash scripts/test_mongodb.sh run memory --suite aggregate
scripts/mongodb_container.sh bash scripts/test_mongodb.sh run memory --suite stable
scripts/mongodb_container.sh bash scripts/test_mongodb.sh run memory --suite concern
scripts/mongodb_container.sh bash scripts/test_mongodb.sh run memory --suite defaults
scripts/mongodb_container.sh bash scripts/test_mongodb.sh run memory --suite replica
scripts/mongodb_container.sh bash scripts/test_mongodb.sh run memory --suite topology
scripts/mongodb_container.sh bash scripts/test_mongodb.sh run memory --suite router
scripts/mongodb_container.sh bash scripts/test_mongodb.sh run memory --suite owners
scripts/mongodb_container.sh bash scripts/test_mongodb.sh run durable --suite owners --case owners_restart
scripts/mongodb_container.sh bash scripts/test_mongodb.sh run memory --suite owner-changes
scripts/mongodb_container.sh bash scripts/test_mongodb.sh run durable --suite dedicated-config --offline
scripts/mongodb_container.sh bash scripts/test_mongodb.sh run durable --suite dedicated-load --offline
scripts/mongodb_container.sh bash scripts/test_mongodb.sh run durable --suite dedicated-ranges --offline
scripts/mongodb_container.sh bash scripts/test_mongodb.sh run durable --suite dedicated-auto --offline
scripts/mongodb_container.sh bash scripts/test_mongodb.sh run durable --suite metadata-indexes --offline
scripts/mongodb_container.sh bash scripts/test_mongodb.sh run durable --suite dedicated-writes --offline
scripts/mongodb_container.sh bash scripts/test_mongodb.sh run memory --suite jumbo --offline
scripts/mongodb_container.sh bash scripts/test_mongodb.sh run memory --suite collection-move --case move_cancel
scripts/mongodb_container.sh bash scripts/test_mongodb.sh run durable --suite collection-move
scripts/mongodb_container.sh bash scripts/test_mongodb.sh run durable --suite move-recovery
scripts/mongodb_container.sh bash scripts/test_mongodb.sh run memory --suite partitions
scripts/mongodb_container.sh bash scripts/test_mongodb.sh run durable --suite partition-moves --offline
scripts/mongodb_container.sh bash scripts/test_mongodb.sh run memory --suite intervals
scripts/mongodb_container.sh bash scripts/test_mongodb.sh run memory --suite partition-batches
scripts/mongodb_container.sh bash scripts/test_mongodb.sh run durable --suite partition-loss
scripts/mongodb_container.sh bash scripts/test_mongodb.sh run memory --suite placement
scripts/mongodb_container.sh bash scripts/test_mongodb.sh run memory --suite ranges
scripts/mongodb_container.sh bash scripts/test_mongodb.sh run memory --suite refinement
scripts/mongodb_container.sh bash scripts/test_mongodb.sh run memory --suite redistribution
scripts/mongodb_container.sh bash scripts/test_mongodb.sh run memory --suite routing-admin
scripts/mongodb_container.sh bash scripts/test_mongodb.sh run memory --suite reshard-control
scripts/mongodb_container.sh bash scripts/test_mongodb.sh run memory --suite reshard-clock
scripts/mongodb_container.sh bash scripts/test_mongodb.sh run durable --suite unsharding
scripts/mongodb_container.sh bash scripts/test_mongodb.sh run durable --suite oplog
scripts/mongodb_container.sh bash scripts/test_mongodb.sh run memory --suite roles
scripts/mongodb_container.sh bash scripts/test_mongodb.sh run memory --suite users
scripts/mongodb_container.sh bash scripts/test_mongodb.sh run memory --suite secure
scripts/mongodb_container.sh bash scripts/test_mongodb.sh run memory --suite session-access
scripts/mongodb_container.sh bash scripts/test_mongodb.sh run memory --suite write-block
scripts/mongodb_container.sh bash scripts/test_mongodb.sh run memory --suite cluster-parameters
scripts/mongodb_container.sh bash scripts/test_mongodb.sh run memory --suite read-limits
scripts/mongodb_container.sh bash scripts/test_mongodb.sh run memory --suite image-expiry
scripts/mongodb_container.sh bash scripts/test_mongodb.sh run memory --suite locks
scripts/mongodb_container.sh bash scripts/test_mongodb.sh run memory --suite interrupt
scripts/mongodb_container.sh bash scripts/test_mongodb.sh run memory --suite cache
scripts/mongodb_container.sh bash scripts/test_mongodb.sh run memory --suite query-settings
scripts/mongodb_container.sh bash scripts/test_mongodb.sh run memory --suite sessions
scripts/mongodb_container.sh bash scripts/test_mongodb.sh run memory --suite session-store
scripts/mongodb_container.sh bash scripts/test_mongodb.sh run memory --suite transactions
scripts/mongodb_container.sh bash scripts/test_mongodb.sh run memory --suite retry
scripts/mongodb_container.sh bash scripts/test_mongodb.sh run memory --suite snapshot
scripts/mongodb_container.sh bash scripts/test_mongodb.sh run memory --suite snapshot-programs --offline
scripts/mongodb_container.sh bash scripts/test_mongodb.sh run memory --suite snapshot-errors --offline
scripts/mongodb_container.sh bash scripts/test_mongodb.sh run memory --suite commit-programs --offline
scripts/mongodb_container.sh bash scripts/test_mongodb.sh run memory --suite transaction-writes --offline
scripts/mongodb_container.sh bash scripts/test_mongodb.sh run memory --suite transaction-faults --offline
scripts/mongodb_container.sh bash scripts/test_mongodb.sh run memory --suite concern-errors --offline
scripts/mongodb_container.sh bash scripts/test_mongodb.sh run memory --suite write-retries --offline
scripts/mongodb_container.sh bash scripts/test_mongodb.sh run memory --suite backpressure --offline
scripts/mongodb_container.sh bash scripts/test_mongodb.sh run memory --suite transaction-overload --offline
scripts/mongodb_container.sh bash scripts/test_mongodb.sh run memory --suite router-transactions --offline
scripts/mongodb_container.sh bash scripts/test_mongodb.sh run memory --suite two-routers --offline
scripts/mongodb_container.sh bash scripts/test_mongodb.sh run memory --suite pinning --offline
scripts/mongodb_container.sh bash scripts/test_mongodb.sh run memory --suite causal
scripts/mongodb_container.sh bash scripts/test_mongodb.sh run memory --suite causal-programs --offline
scripts/mongodb_container.sh bash scripts/test_mongodb.sh run memory --suite streams
scripts/mongodb_container.sh bash scripts/test_mongodb.sh run mongodb --suite stream-restart --offline
scripts/mongodb_container.sh bash scripts/test_mongodb.sh run mongodb --suite routed-stream-restart --offline
scripts/mongodb_container.sh bash scripts/test_mongodb.sh run mongodb --suite stream-sharding --offline
scripts/mongodb_container.sh bash scripts/test_mongodb.sh run mongodb --suite cross-rename --offline
scripts/mongodb_container.sh bash scripts/test_mongodb.sh run memory --suite watch-programs --offline
scripts/mongodb_container.sh bash scripts/test_mongodb.sh run memory --suite split-events
scripts/mongodb_container.sh bash scripts/test_mongodb.sh run memory --suite diagnostics
scripts/mongodb_container.sh bash scripts/test_mongodb.sh run mongodb --suite command-directory --offline
scripts/mongodb_container.sh bash scripts/test_mongodb.sh run mongodb --suite backup-barriers --offline
scripts/mongodb_container.sh bash scripts/test_mongodb.sh run memory --suite profiling
scripts/mongodb_container.sh bash scripts/test_mongodb.sh run memory --suite explain
scripts/mongodb_container.sh bash scripts/test_mongodb.sh run memory --suite metadata
scripts/mongodb_container.sh bash scripts/test_mongodb.sh run memory --suite settings

# A release check uses the production STO/RocksDB binary.
scripts/mongodb_container.sh bash scripts/test_mongodb.sh run durable
scripts/mongodb_container.sh bash scripts/test_mongodb.sh run durable --suite storage

# Independently check the published obligations against the pinned 8.0 binary.
scripts/mongodb_container.sh bash scripts/test_mongodb.sh run mongodb
```

The `fast` suite runs the production listener, command engine and C
adapter. It keeps the full plan in order, excluding only recovery,
shell method histories,
three-voter deployments including active index builds,
the read-limits suite, the timed query sampling suite,
the waits for background pre-image deletion and TTL removal,
the automatic resharding clock, timed collection moves and
the two successful key removals. It still checks the canceled
collection move, cleanup metrics and the `reshard-control` cases.
`reshard-clock` budgets ten minutes to observe automatic completion.
`unsharding` exercises key removal over the wire and through the C driver.
`redistribution` includes all three suites. Use a focused suite for changes
in a deferred area. Run the default suite for checkpoint evidence.

Run independent deployment groups alongside the foreground checks.
Allow ten workers for Mako's embedded routers and six for MongoDB's
separate server and router processes. Start timed conversions with a
cleanup phase first, followed by other timed replacements, rejection
controls, and groups that wait for background expiration. At most two
workers run three-voter deployments. Each completes its entire group,
including shutdown, before starting another. A server that misses the zone or collation
prerequisite could spend the entire replacement interval on the command.
The rejection cases remain in the fast suite.
They have distinct directories, processes, ports and results. The
report merges counts in plan order and includes every bootstrap.
On Mako, keep the deployment with the most driver histories among
the ordinary groups on the foreground thread. Other independent
groups can overlap within the same worker limit. All histories
on one deployment still run sequentially in the specified order.
`deploymentTimes` records elapsed seconds, profile, history count and the
first and last history names for each group. Overlapping durations do
not add up to the total wall time. Timing has no effect on expectations.
`slowestHistories` lists up to twenty individual execution times,
excluding server startup. It contains only the history name,
profile and elapsed seconds.
Each Mako run takes a private executable copy before hashing it.
Even if Cargo rebuilds the program, all restarts use that same copy.

To keep developing during a longer independent check, commit or stage
the intended specification and harness first. Run
`scripts/mongodb_container.sh --staged bash scripts/test_mongodb.sh run mongodb --offline`.
It prints the Git tree ID and mounts a read-only archive of the
specification, contract harness, launch scripts and reference lock.
Unstaged changes are excluded. This path needs no Mako build or
submodule. The runner verifies separate specification and harness
digests before and after execution. They identify the rules and the
code used to evaluate them in each report. For `memory` or `durable`,
`--staged` also snapshots Rust and native dependencies, including the
recorded Lion submodule revision. These targets use a separate build cache.

Use `run mongodb --suite shard-analysis-command` for the BSON and
direct C driver checks. Use `--suite reply-fields` for two-shard
measurements with deferred deletion on either or both donors.
The separate `shard-analysis` suite and the
full run invoke the published
[`db.collection.analyzeShardKey` method](https://www.mongodb.com/docs/v8.0/reference/method/db.collection.analyzeShardKey/).
The first online run caches the SHA-256 verified
[mongosh 2.14.4 Linux x64 archive](https://github.com/mongodb-js/mongosh/releases/tag/v2.14.4)
in the target directory under `mongo-tools`. The runner records the
shell version and executable digest, disables telemetry, uses a fresh
home and connects only to the current test port. The `wire`, `client`,
`fast` and offline model checks have no shell dependency.

Use `--offline` for a provisioned environment. Set
`MAKO_MONGODB_FAST_TARGET_DIR` on the host to reuse incremental Cargo
artifacts. Both `check` and `run` compile a fresh contract before
running the offline tests. The Linux container uses up to six workers
by default. Workers inherit the compiled plans, keep module fixtures
together and run each discovered test once. Missing, failed, duplicate
or incomplete modules stop the run before any deployment starts.
Use `--check-jobs 1` for serial diagnostics or choose a worker count
from 1 to 8. The report's `offlineChecks` records test and module
counts, workers and test seconds. `preparationSeconds` separately
measures plan compilation and test discovery. Neither interval
includes a deployment.

For several complete MongoDB suites on one revision use
`run mongodb --offline --suite exchange --also-suite forwarded-options`.
Repeat `--also-suite` for each further selection. This invocation
checks the immutable plans and offline tests once, verifies the
specification and harness digests in each new worker and runs
the selections in order. Each suite starts its own deployments
and writes its own report. Count shared preparation time once.
Any comparison failure gives exit status 1, otherwise a pending
review or public difference gives 3. A broken run or a changed
file stops the batch. Single-case runs keep their own offline gate.

Add `--audit-report` to validate the saved evidence immediately for
one or more complete MongoDB suites. For example, use
`run mongodb --offline --suite compression-ping --audit-report`.
The parent verifies the complete manifest before creating any worker.
Each suite runs in a fresh child. When it exits, the parent reads that
child's report from disk, rejects duplicate JSON keys and checks the
specification, harness, offline invocation, planned histories and
verdict with the same suite audit used by `reference-report`. The
child cannot change the parent's in-memory plans. The audit preserves
the original exit status including a failed or disputed prediction.
An invalid report stops the batch. Keep the separate release audit
for checks that combine multiple reports, targets and observers.

During plan generation and digest calculation, Python defers cyclic
garbage collection for the bounded trees and restores the prior
setting even on an exception. Each short-lived worker
[freezes its inherited objects](https://docs.python.org/3/library/gc.html#gc.freeze)
before running tests. The parent and serial path keep their original
collection settings. These optimizations retain no state across runs.

During a single offline invocation, the checker reuses
successful citation validation keyed by the exact rule, lock,
command and line-bound files and the reviewed field locations. It
returns fresh rules to each caller. Re-extraction checks every
reference against the original source text. No server observation
or verdict participates in this cache.

Use the [reference audit](validation/README.md) to reconcile a full
set of MongoDB and standalone driver reports against the manifest.
Read [private call and peer positions](validation/README.md#reading-private-driver-calls)
separately from MongoDB steps and whole-program credit.
A run writes one fresh JSON verdict under
`$CARGO_TARGET_DIR/mongodb-spec/reports/<target>/`. It contains digests,
counts and failing obligations, with no response corpus. An adapter failure
requires diagnosis before attributing a violation to a server. Passing the
in-memory lane says nothing about persistence.

Exit code 1 denotes an ordinary failure. A run that reaches a registered
source review checks the original predicate independently of all mandatory
checks, records whether it matched and returns 3 if no ordinary check
failed. This includes the default full suite while a review is open.
Review checks cannot bind handles. A source review blocks a clean verdict
even if the current deployment meets the disputed requirement. See the
review history for [Stable API](interface.md#stable-api-selection),
[hostInfo](progress.md#diagnostics), [sparse indexes](progress.md#metadata-validation),
[merge actions](progress.md#merge-action-combinations),
[standard views](progress.md#standard-views),
[plan cache versions](progress.md#plan-cache-and-index-filters) and
[global concern defaults](progress.md#global-concern-defaults).
For a direct source conflict with no documented alternative, a
`mandatoryReview` keeps the original rule in the required set. Its
failure returns 1. A run that passes the rule still returns 3 while
the conflict is open. See [capped collections](progress.md#capped-collections),
[operation filters](progress.md#backup-locks-and-operation-filters)
and [pipeline explanations](progress.md#pipeline-explanations).
Only a new source review decision can close a review. Never substitute
a value from an endpoint.

The [decision ledger](reviews.json) tracks all 117 initial questions.
Each decision names its basis and any additional rules whose sources
support it. The checker rejects omitted questions, a decision on an
open rule or an unpaired public comparison. When a release requirement
contradicts a published condition, retain both checks. The
`publishedAgainst` field names the independent required rule on the
same step. Export both predicates before execution. A failed required
rule remains an ordinary failure. A difference confined to these
public checks is `public-difference` (exit 3). The report lists
`publishedChecks` separately from unresolved `sourceReviews` and
permitted C driver `publishedExamples`. A decision alone confers no
passing credit.

The separate [primary catch-up suite](interface.md#aborting-primary-catch-up)
uses fresh MongoDB members with replication controls enabled. Select
`run mongodb --offline --suite primary-catchup` explicitly. Its public
commands are included in the field inventory. The default deployment
selection excludes this fixture.

The [chaining suite](interface.md#secondary-to-secondary-replication)
uses a fresh group for each of ten histories. Select
`run mongodb --offline --suite sync-chaining` explicitly. The
override and disabled-request cases share an initial sequence.
Each required switch to a secondary uses a prior read showing that the
selected source is ahead. Compare the committed setting with the
parameter on each individual member. The third history pauses a donor
and requires independently measured timestamp lag before the warning.
The [read isolation histories](interface.md#read-isolation-during-replication-lag)
hold replication while checking snapshots, inherited read levels,
causal deadlines and stale settings. Select `--case voter_snapshot_lag`,
`--case voter_default_causal_lag` or `--case voter_stale_defaults` to
run one history with its own setup.
Select `--case driver-lag_causal` or `--case driver-lag_noncausal`
for the [monitored C sessions](interface.md#c-sessions-during-replication-lag).
Each case runs in one C process from setup through final readback.
The [read-only transactions](interface.md#read-only-transactions-during-replication-lag)
run as `--case voter_committed_majority` and
`--case voter_committed_snapshot`. Both check a successful read
and a commit deadline, followed by a new transaction after recovery.

Use `--suite routed-lag` to check the [router's read defaults](interface.md#read-defaults-through-a-router-during-replication-lag)
on a three-member config shard. It requires both server binaries and
isolates replication controls from other router selections.

Use `--suite partition-source` for two fresh three-member sets.
Two private loopback relays separate the primary from one passive
member. Check the effect of one explicit source request with chaining
disabled and automatic selection with a single local override.
Each set must prove two-way isolation and recovery.

Use `--suite await-commit` for the private five-member
[commit progress check](interface.md#commit-progress-during-awaitdata).
Reserve one reader and pause the other three secondaries. Check both
operation positions and the deadline for the held `getMore`.
The report records elapsed times in nanoseconds.

Use `--suite voter-sync`, `--suite member-discovery` and
`--suite initial-sync` to check source addresses and rejection codes.

The [record replication suite](mongo80/record_replication.py)
requires a separate three-member MongoDB set with the record ID flag
enabled during each node's startup. Select
`run mongodb --offline --suite record-replication` explicitly. Verify
the setting on every member before exercising the option. Require the
same mapping for 500 keys across the set. Inspect the local oplogs
using filters restricted to this fixture's collection and two keys.

The [member discovery suite](mongo80/member_discovery.py) starts a
separate MongoDB group with a primary, visible passive secondary, hidden
delayed secondary and arbiter. Select
`run mongodb --offline --suite member-discovery`. This history includes
its own initialization. Bind member addresses before any replies arrive.
After majority reads on all data members, compare the two write positions
with the earlier acknowledged insert. Check the advertised address lists
and the role fields independently for all three OP_MSG spellings.

The [initial sync suite](mongo80/initial_sync.py) starts with two
members and adds a nonvoting member after both have acknowledged one
write. Run `run mongodb --offline --suite initial-sync`. Only that
new member has test commands enabled. Pause after source selection,
require the progress fields and check their explicit suppression.
Redirect the member to the secondary. Inspect both attempts in order,
then check the new secondary's status and the copied row. The fixture
controls are frozen alongside the operations and earn no command credit.

The [voters suite](mongo80/voters.py) uses three loopback members with
separate data directories on a private deployment named `specRS`.
It requires a persistent target. A deployment adapter selects a single
listener for initiation. On Mako that listener must belong to the
initial Raft leader. The launcher requests a local readiness message.
Only the public MongoDB interface can establish a member's subsequent
role and conformance. The client gets three seeds and an explicit set
name. Each election change and member interruption gets a fresh private
set. The recovery history interrupts only the owned secondary and
reuses its port and storage without another bootstrap. Select it with
`--suite voters --case voter_restart` on a persistent target.
Do not expose this test deployment to untrusted clients.

Each history changing cluster-wide concerns or membership settings or
requesting a role or sync-source change runs on a private replica set.
The verdict includes all setup attempts and steps in its totals and
records repeated setup histories as `additionalReplicaBootstraps`. The
coverage inventory counts each generated history once.

Use `--suite forced-stepdown` for the [one-voter election checks](interface.md#forced-stepdown-on-a-single-member).
Each history runs on its own set. The default selection includes all
three histories. A successful run requires an early unfreeze, a new
election on the same connection and exact state after the transition.

The [session-store suite](mongo80/session_store.py) runs the synchronization,
restart and six [unknown session](interface.md#session-ownership) histories
on separate private replicas with
`logicalSessionRefreshMillis=1000`. Each starts after a dedicated
probe UUID reaches the shared store. The two database-level
`published-reads` projections each use a fresh copy of that setup.
The synchronization suite checks the local session record,
then polls the documented listing for that UUID. Only an empty, exhausted
batch can be pending. A 30-second test deadline bounds the wait without
asserting a server timing guarantee. After synchronization, require the
same UUID and owner in a read of `config.system.sessions` and the listing.
The recovery case repeats those reads after a flush, interruption and
reelection, without refreshing the session. For previously absent IDs,
check both the local cache and the synchronized store. A fresh marker
establishes the synchronization point after the command. Keep the
manual's no-effect prediction and the release test's record count as
separate verdicts. Stage restrictions and C
cursor calls use the ordinary replica profile.

The [router profile](interface.md#single-config-shard) uses the production
member and embedded router listeners on Mako. Independent validation
starts a private config server and a separate `mongos` from the same
verified 8.0 archive. The report includes the router binary digest.
The routed profiles enable discovery on a single router seed in libmongoc.
The profile tests the 8.0 [config shard](https://www.mongodb.com/docs/v8.0/core/sharded-cluster-config-servers/#config-shards)
role with one local member.

The separate [two-shard profile](interface.md#second-shard-membership)
uses an independent data member. Each member has a private directory,
port and replica set. On Mako the approved loopback peer is fixed at
startup using reciprocal `--makoShard` and `--makoConfig` options.
Use these test clusters only on a trusted host. They have no
authentication or TLS. A command cannot select a new network endpoint.
Run `owners` for placement and `owner-changes` for empty primary moves
and shard draining. The [populated donors](interface.md#evacuating-the-final-interval)
run as `--case owners_last_ordinary` and `--case owners_last_jumbo`.
Each requires a separate two-shard deployment.
Use `dedicated-config` to [convert and restore a config shard](interface.md#conversion-to-a-dedicated-config-server)
with another shard holding the application data. Durable runs also
interrupt the drain and reopen the dedicated deployment.
Use `dedicated-load` to [drain a populated config shard](interface.md#draining-unsharded-collections-from-config).
For a fast check, select `--case dedicated_load_drop`. Movement takes
at least five minutes and has its own fresh two-shard deployment.
Use `dedicated-ranges` for [chunk counts with balancing stopped](interface.md#sharded-ranges-during-config-conversion).
Use `dedicated-auto` for [automatic migration](interface.md#automatic-evacuation-of-one-range).
Select `--case dedicated_auto_move` to verify the payload and UUID
without waiting for final range deletion. Select `--case dedicated_auto_move_indexed`
to include index definitions and hinted reads or `--case dedicated_auto_restart_indexed`
to cover those checks across restart. The full suite also requires
conversion to finish after any pending cleanup.
Use `--case dedicated_auto_watched` to [follow the donor task](interface.md#observing-the-deletion-task)
before and after a short command deadline.
Use `--case dedicated_auto_cleanup` for a [shorter deletion interval](interface.md#waiting-for-an-evacuated-range)
with an explicit wait on the donor. This case also runs in the fast suite.
Use `--case dedicated_auto_complete` to retain the default delay.
Use `partition-drain` to check [automatic evacuation of split data](interface.md#evacuating-a-split-collection),
including an initially populated recipient and an indexed restart.
Use `partition-pause` for [collection balancing and migration controls](interface.md#pausing-automatic-range-migration)
through observed rounds, release in both orders and restart.
Use `dedicated-writes` to check the [address map and first assignments](interface.md#first-writes-with-a-dedicated-config-server)
when config stores only cluster metadata.
Use `jumbo` to [mark, clear and relabel an indivisible range](interface.md#clearing-an-indivisible-range)
on two private shards. Each observation of a new label can wait up to two minutes.
The durable suite also flushes and restarts the two members on either side of a clear.
The `collection-move` and `move-recovery` suites
exercise cancellation, timed completion, a C client and persistence.
Run `partitions` for blocking migrations, owner checks and cursor reads.
Run `partition-moves` for [successive moves](interface.md#successive-blocking-chunk-moves),
including an index repair and a restart before moving the last chunk.
Run `partition-cleanup` for [manual cleanup timing](interface.md#cleanup-after-manual-migration),
including pending ranges on a donor that still owns other records.
Run `partition-admission` for [manual migration permission](interface.md#manual-moves-while-migrations-are-disabled),
including retry, collection scope, restart and explicit write concerns.
Use `partition-distribution` for [per-shard counts and BSON bytes](interface.md#physical-distribution-on-a-pair-of-shards)
during donor retention and after blocking deletion.
Run `metadata-indexes` for [cross-shard index diagnostics](interface.md#cross-shard-index-diagnostics)
and repair on fresh private members.
Run `partition-growth` for [distributed reads after additional writes](interface.md#growth-after-a-range-move)
on both owners, including large payloads and a C driver cursor.
Run `partition-atomic` for [targeted findAndModify operations](interface.md#atomic-writes-on-a-range-owner)
and owner-by-owner state checks.
Run `partition-results` for [counts, distinct and grouped results](interface.md#counts-and-groups-across-range-owners).
The persistent profiles also reopen both members and repeat the reads.
The [partition-loss](interface.md#one-unavailable-range-owner) suite
interrupts one private member after a flush. Its persistent case
restores the same data path and endpoint. The memory profile exercises
only the loss and checks before restoration.
Use `--suite index-outage` for [index requests with an unavailable owner](interface.md#index-requests-with-an-unavailable-owner),
including repair and removal after the original voter returns.
Use `--suite cursor-outage` to check [batched reads during shard loss](interface.md#cursor-batches-during-shard-loss)
before a find or between find and getMore.
Use `--suite cursor-outage-client` for [libmongoc iteration with an unavailable owner](interface.md#c-driver-iteration-with-a-missing-owner).
The [later interruption](interface.md#shard-loss-between-c-cursor-calls)
holds a single C process open while checking the first batch and changing the batch size.

The [query-analyzer suite](mongo80/query_analyzer.py) checks configuration,
empty listings, catalog changes and role boundaries. The separate
[query-samples suite](interface.md#query-sampling) runs two timed workloads.
Only the latter uses one-second sampling intervals and a 16-second
sample lifetime. Allow a TTL monitor pass for expiry. Sampled filters
and write bodies can contain application data. All workloads use fresh
synthetic records and disposable storage.

User catalog histories have separate temporary servers. Requests carry
an empty password marker. Only the local adapters generate disposable
input during setup. The offline codec check uses a fixed marker.
These processes use loopback without TLS. They receive no real account
data. The runner suppresses sensitive failure payloads. The user suite
tests administration with access control disabled.

The [secure suite](mongo80/secure.py) requires TLS and access control.
Every history has a fresh local server and trust root. The harness uses
OpenSSL 3 to create a one-day loopback certificate, deletes the signing
key before startup and removes the directory after shutdown. Both
clients verify the server certificate. The C adapter receives account
inputs on its private pipe. Reports contain the failing step and rule
identifiers and omit the account payloads. There is no external
connection string or account input.

Use `--suite builtin-roles` for the [database role matrix](interface.md#local-built-in-roles).
It includes raw metadata queries and nine independent C programs on
private one-member deployments. The administrator, subject and
observer use distinct clients. The live case leaves all three open
across grants and revocations. Use `--suite cursor-roles` to check
[permissions between batches](interface.md#permission-changes-between-cursor-batches)
on two cursors with independent implicit sessions.

The [session-access suite](mongo80/session_access.py) combines TLS,
authorization and a one-member replica. Each history starts with its
own initiation and primary check. The C driver keeps two cursor owners
and an operator on separate clients. The inventory history binds local
owner identifiers to the implicit sessions of both open cursors.
It checks access for default, named and all-user selectors on local
and stored lists. Stored selectors use a filter for an unused UUID.
The MongoDB process also uses a temporary owner-only
[member key file](https://www.mongodb.com/docs/v8.0/tutorial/deploy-replica-set-with-keyfile-access-control/).
The one-member Mako profile has no inter-member connection. The
checks give no coverage for peer authentication.

The [write-block suite](mongo80/write_block.py) uses a fresh one-member
set per command history and an authenticated TLS set per C history.
It tests write admission for ordinary and bypass accounts and requires
reads of the collection after every attempted write. An unresolved
release cannot leave another history blocked.

The [cluster-parameters suite](mongo80/cluster_parameters.py) covers
selection, updates and persistence of two cluster settings. Each
writer gets a fresh replica. The C driver checks both selectors and
permissions. A durable run also reads both values after a flush and
process restart.

The [read-limits suite](mongo80/read_limits.py) requires a profiled
unbounded control on each qualifying replica. A missing or too-fast
control fails the history and leaves the timeout untested. Check the
recorded step before diagnosing the deadline. The TLS cases run both
an ordinary reader and a user with default timeout bypass. No client
clock or socket timeout can satisfy a server timeout rule.

The [ttl-removal suite](mongo80/retention.py) observes actual
background removal of a measurement bucket, an ordinary record with
two dates and a document with an expired clustered key. Keep both
dates in an unconfigured clustered control. Each poll accepts only
the original complete batch or the final set of survivors. A
120-second timeout is an observation failure. Server time must
satisfy the fixed [date bounds](interface.md#background-ttl-removal).

The [image-expiry suite](mongo80/expiry.py) sets a four-second image
lifetime on an isolated voter. It observes an actual purge through
collection counts, change streams and server metrics. The adapter
allows up to 120 seconds for a background pass. Exceeding that window
means the adapter failed to establish the purge precondition. No
specific deletion schedule is required by the specification.

Each standalone backup history runs in its own process. The
`backup-barriers` suite also uses private sharded deployments to
check both published timeout names during a prepared transaction and
after commit or abort. Measure lock depth on both owners separately.
The `locks` suite checks administrative lock counts, bounded writes,
visibility and the legacy `currentOp` command, including an open source
question about filter precedence.

The `interrupt` suite uses two connections to its own private standalone
server. It issues `killOp` only against the blocked insert started by
the same history. The operation ID has to pass two independent checks
inside that history. The runner accepts no externally supplied ID.

The storage suite checks journaled writes and explicit flushes across
controlled process interruption and restart. It runs only on persistent
targets. A memory verdict records these histories as inapplicable.

The [oplog suite](mongo80/oplog.py) uses a separate one-member set
for each history. It appends uniquely marked no-ops, checks capacity
and retention controls and interrupts the owned process with and
without an explicit flush. The resize changes a logical limit. The
histories write only small test documents.

The scheduler checks the model's private `catalog_` database names
within each deployment before startup. Raw requests and driver calls
must use separate private databases across histories. Direct database
fields and both ends of a rename count. The check does not infer
all namespaces embedded in pipelines or arbitrary command bodies.

Each standalone history containing setParameter or validateDBMetadata
runs in its own process and temporary directory. This keeps runtime
changes and cross-database catalog checks isolated. The [configured standalone profile](mongo80/configured.py)
passes a fixed set of server parameters to the owned process.
The settings suite checks controlled restarts with and without
startup overrides in the persistent profiles.

The [query-settings suite](mongo80/query_settings.py) checks standalone
rejections and uses a fresh configured replica member per catalog history.
The persistent case reuses the same port and directory after each
interruption. It waits for the member to become writable again without
reinitializing its replica configuration.
Mako currently accepts a bounded grammar for named collections. It covers
scalar comparisons, sort keys, distinct keys and match/sort pipelines.
Find index settings accept one matching namespace. The identifier comes
from Mako's typed shape encoding. It is stable across restarts within
this implementation and has no promised identity across products.
SBE, broader shape syntax, multi-namespace hints, multi-voter propagation,
concurrent changes and authorization of settings need separate checks.

The [replica profile](mongo80/replica.py) uses one local member. Its
setup is itself a checked history. A filtered case includes the required
setup automatically. A failed setup blocks all dependent histories in
that profile. This profile cannot demonstrate replication to another
member, an election between voters or failover.

The default target suite runs OP_MSG, the initial OP_QUERY handshake
exception and the pinned C driver. `legacy-handshake` tests only initial
greetings and the transition to modern commands on the same connection.
`--suite wire` skips the driver build. `--suite client` exercises
[public API histories](mongo80/client.py) through a small
[libmongoc adapter](../../../tests/mongodb/contract/driver.c). The C
adapter emits typed observations to the checker and has no expectations.
Build libmongoc with the image's Snappy, Zstandard and zlib development
packages. The cache distinguishes this build from older codec-free ones.
The `compression` suite exercises raw envelopes and C URI configuration.
`compression-client` selects just the six private client histories and
their [transport checks](interface.md#libmongoc-compressor-configuration-and-transport).
Use `run mongodb --offline --suite compression-ping` for the
[four URI examples and two-codec control](interface.md#compression-uri-examples).

Use `run mongodb --offline --suite message-sections` for the
[physical sections](interface.md#op_msg-write-sections) of collection
and client bulk writes across both handshake forms and four codec
settings. Three additional histories verify the number of requests for
[singleton and mixed-size writes](interface.md#one-round-trip-per-write-group).

Use `run mongodb --offline --suite compression-negotiation` for all
eight server compressor sets, every ordered offer in the raw and both
C handshake modes, reconnects over plain sockets and TLS, and compressed
exhaust batches. The relay observes the C traffic on private plain sockets.
Each history uses its own client and private collections. Failed local validation
must produce an empty list of command-started events.

The retry suite includes controlled loss of a reply on a private
loopback connection. The adapter checks the withheld acknowledgment
against a separate precompiled predicate. Only verdicts and digests
survive the run. The specification has no access to those replies.

## Load balanced services

Run `--suite balanced-endpoints` on the MongoDB target. The
[endpoint cases](mongo80/balanced.py) use two private routers with
separate normal and load balancer ports. A loopback
[proxy](../../../tests/mongodb/contract/balance_proxy.py) supplies
the real TCP endpoints in a PROXY protocol v1 header. One listener
always picks the first router. Another distributes new connections
round robin. Sockets retain the same destination until close.
Each history starts on a fresh pair.

Bind the two initial service ObjectIds on the wire. Check reuse
across connections, the later omission and the live connection
count on the first router. In the C program, bind the id on the
driver's own handshake. Check it against the four command event
getters for an explicit hello and ping. These identities remain
local to the history. For an undeclared initial greeting the
[release test](https://github.com/mongodb/mongo/blob/11d6674e73e4b36060314e68d7a12656d6a12aab/jstests/sharding/load_balancer_support/load_balancer_hello.js#L80-L87)
comments on a disconnect but calls a helper requiring success
without serviceId. The rule follows the executable assertion.

Run `--suite balanced-pools` on MongoDB for the six published
[pool and pinning series](mongo80/lb_programs.py). The 36 programs
use the pinned PyMongo observer for the full event sequences.
The [pinned C test runner](https://github.com/mongodb/mongo-c-driver/blob/278b25d8387b3d8454098dde4f27152b81961d1e/src/libmongoc/tests/unified/runner.c#L1495-L1501)
skips CMAP assertions. Keep this observer's result separate from C
driver behavior. Use public command cursors for the exact metadata
batch sizes. Each program checks outcomes, required checkout counts
and the specified order within each event channel. A client event
stream ends before cleanup. For failCommand, install through the named
client, disable again and confirm the activation count across the
fresh pair. The SASL continuation test uses TLS, private member keys
and one temporary SCRAM account.

Use `--suite balanced-logging` for the four remaining load balanced
programs in the C corpus. The [log contracts](mongo80/balanced_logs.py)
require exactly one LoadBalancer server, two initial LoadBalanced
topology descriptions and the terminal change to Unknown. Include
all topology messages, even unexpected heartbeats. Wait for the
server callback before testing selection logs. During a successful
insert and failed find, compare the service id in each structured
message with the hexadecimal form of the ObjectId in the public C
command callbacks. Verify the insert with a separate readback.

That selection also runs six [C cursor controls](mongo80/balanced_cursors.py).
Compare a complete first batch, one or two continuations and three
points of early destruction. The [identity checks](interface.md#load-balanced-c-cursors)
apply to the service, the server connection and the cursor.
Pool checkout assertions stay on the separate observer.

Three further [failure controls](mongo80/balanced_cursor_faults.py)
exercise the C cursor against a single backing router. Check the
one-shot activation counter, public errors and connection identity
across a dropped getMore, a dropped killCursors and a rejected getMore.
Each runs in a separate temporary deployment.

## Explicit encryption

Use MongoDB Community with the [public C driver](https://www.mongodb.com/docs/languages/c/c-driver/current/security/in-use-encryption/)
and an isolated build of libmongocrypt. Populate the cache once
and run the private replica suite offline.

```sh
scripts/mongodb_container.sh bash scripts/test_mongodb.sh driver --encryption
scripts/mongodb_container.sh --staged bash scripts/test_mongodb.sh run mongodb --offline --suite key-vault
```

Each [key management program](mongo80/key_vault.py) uses a new
one-member replica set, a private database and one C process. Match
the UUID, BSON types, dates and key bytes across inserts and lookups.
Require majority reads and writes, document preimages, cursor exhaustion,
and a full read after each sequence of changes. The fixture contains
public test data only. One document names AWS and is used exclusively
for metadata operations. The only configured key provider is local.
The [source checks](../../../tests/mongodb/contract/published_vault.py)
project each program onto the published case and reject changes to
its inputs, results, events or collection outcome.

The [explicit operations](mongo80/vault_explicit.py) check empty
and multiple alternate names, named local providers and the exact
size of custom material. The published decrypt input also supplies
the deterministic encryption vector. Check the BSON subtype and all
bytes, then decrypt with a separate process using the UUID lookup.
A 50 ms wait separates decrypt calls in the cache cases. A one
millisecond lifetime requires two majority finds and disabling
expiration requires one.

The [rewrap and error cases](mongo80/vault_writes.py) keep unselected
documents opaque. A missing alias yields a single find and no bulk
write. A named local rewrap changes the provider, wrapped bytes and
update date of one UUID. Check those bytes in the subsequent read.

Only the five write concern cases use the private key vault profile
with test commands. Require a successful one-shot installation,
exactly one activation and explicit disable. After an injected
acknowledgment error, the [majority snapshot](https://www.mongodb.com/docs/v8.0/reference/read-concern-majority/)
can still precede the write. Require a complete old or new image there,
then the complete new image on the primary. Require the new image
under majority read concern after the same one-member primary has
acknowledged a later majority write to a separate collection.

The [build](../../../tests/mongodb/contract/vault_build.py) verifies
the two source archives, builds the library and driver in a separate
prefix and checks the installed package versions. The report records
the adapter and three shared object digests. The regular adapter
continues to use the original build. The suite uses no cloud account,
external query analyzer or Enterprise server. Credentials and key
payloads stay out of diagnostics.

## OIDC protocol

Run `--suite oidc-protocol` on the private MongoDB target.
The [programs](mongo80/oidc.py) cover all six no-retry cases from
the C driver. Their source requirements still identify a deployment
using MONGODB-OIDC. The [protocol fixture](../../../tests/mongodb/contract/oidc_target.py)
exercises the public client and a Community command server independently.
MongoDB requires [Enterprise](https://www.mongodb.com/docs/v8.0/core/oidc/security-oidc/)
for self-managed OIDC. This run cannot establish whether an identity
provider, signature, audience, group or role is accepted.

The local peer checks the actual BSON handshake, callback generation,
credential reuse and command order. It supplies the successful SASL
responses from the [driver specification](https://specifications.readthedocs.io/en/latest/auth/auth/#mongodb-oidc).
It accepts only fixed non-credential test strings. The separate
MongoDB process sees one of two fixed CRUD operations after the peer
checks the driver request. The test server supplies the actual
response, stored documents, dropped connection, code 391 and code 18.
For the SASL error probe it receives an empty payload. A separate
controller installs and disables the exact published test points and
checks their activation counts. The successful cached reconnect must
leave the second point unused. No external service is contacted.

The three additional programs exercise callback and credential
ownership, single registration per client or pool, expiry durations
and cancellation. Count only explicitly required callback results.
The timeout flag distinguishes a null return from a credential that
is still usable.

## Queryable Encryption

Run `--suite queryable` on the private MongoDB target. This uses the
same [local encryption build](../../../tests/mongodb/contract/vault_build.py)
as the key vault cases. Each [program](mongo80/queryable.py) starts on
its own replica. One plain client seeds the public key document, creates
the encrypted collection and reads back stored data. A second client
requires `bypassQueryAnalysis: true`. The adapter only accepts local
providers. These checks require no external query analysis or KMS.

The [published bypass case](../../../tests/mongodb/contract/published_queryable.py)
checks the first client's raw encrypted field and exact tag against the
published example. The application sends the explicit payload after
discovering the schema. Its read requires the plaintext field and the
published root fields. The C driver also performs a metadata lookup on
the key vault. Check that lookup in the live trace, and project the four
published events using the pinned C test runner's rule for that lookup.
Failure reports withhold payloads.

### Range queries

The [range model](mongo80/qe_range.py) uses an ordered domain for date,
int32, int64, double and Decimal128. Double and decimal each have both a
bounded precision-two configuration and an unbounded configuration.
The predicate evaluator computes rows, cardinality and errors from the
input positions. The [source comparison](../../../tests/mongodb/contract/published_qe_range.py)
reconstructs the seven complete automatic suites including their
requirements, initial documents, operations and assertions. The
unbounded Decimal128 suite is restricted to a replica set.

In the [conditional contracts](inventory/conditional.jsonl),
`requires` describes the unavailable operation and `explicitHistory`
identifies a separate [C driver program](mongo80/qe_explicit.py).
An explicit `results` check evaluates the same read. A `singleton`
check lowers equality or single-value membership to a closed interval
on this scalar domain. A `reject` check requires a local encryption
error and no value or database command. Automatic error text remains
a source obligation. Schema-specific wrong-type cases without an
explicit counterpart have no such link. All automatic cases remain
gated in the published assertion counts.

The two unbounded range schemas have four [server controls](interface.md#plain-commands-on-encrypted-fields)
on the original literal int32 operands. The unindexed equality case
has a separate control for the find operation alone. None substitutes
for the automatic client rejection.

Five bounded schemas supply a type through explicit minimum and
maximum values. Insert one valid value and check a rejected bound
of another BSON type at the same numeric position. A correctly
typed retry must find the original row. The additional WrongType
example also checks rejection on encrypt, an int64 trim factor
in the field map, the int32 C setter and a sorted read. All six
programs use the local key fixture with automatic analysis disabled.
Four wrong-type examples for unbounded double and Decimal128 retain
only their source assertions. Explicit options in those examples
have no typed endpoint to identify the expected BSON type.

Each live application receives only values already checked and bound
by an earlier public API call in the same process. Both bound operands
of an interval and every encrypted insert are checked again in the
actual command events. The unencrypted client owns the explicit API.
The application independently selects its decryption key under majority
read concern. Read-only scenarios sharing the same initial pair run in
one history. The separate pair at the configured limits and all final
readbacks are checked in identifier order.

[Prose examples](mongo80/qe_prose.py) also exercise the C suite's
eight cases on the same private namespace, with its published key,
schemas, positional IDs, typed values, operators and type exclusions.
These cover a direct round trip, both endpoints, open intervals,
an aggregate expression in `$expr`, and invalid inputs. The
Decimal128 values use exponent zero as constructed by the C test,
while its schema bounds use a trailing zero.

### Range writes and stored data

The [range CRUD programs](mongo80/qe_crud.py) apply five actions to
each of the seven configurations. Starting with values zero and one,
a predicate above zero selects one document. Reads preserve both
values. Update and find-and-modify change one to two, with the latter
returning the pre-image. Delete removes one. After each operation the
plain client checks every remaining encrypted value and its tag vector.
The application independently checks the decrypted collection.

The [source comparison](../../../tests/mongodb/contract/published_qe_crud.py)
checks every expected operation and the complete five-event group.
The public test vectors are stored once under `rangeVectors` in
[qe_inputs](inventory/qe_inputs.jsonl). Each `$$qeInput` in the
conditional inventory selects a value from that row by dotted path.
The pinned vector digest covers the seven automatic query payloads and
21 ordered tag lists. The live explicit query uses its own bound
operands. The stored tags are checked byte for byte. A `storedTags`
link records this separate obligation.

### Encrypted field maps and collection helpers

The [field programs](mongo80/qe_fields.py) distinguish a remote
empty schema, existing unindexed data and a locally configured map.
They use the published data key and values and verify the stored
document after each example. The range defaults check omits both
sparsity and trim factor on the collection and in the explicit API.

The [collection programs](mongo80/qe_catalog.py) follow the C driver's
lookup order across explicit options, a local entry and remote metadata.
They check the observed sequence and independently inspect collection
and index state through a second client. A late error on an invalid
state collection name leaves two earlier creates visible.
The [published suite](../../../tests/mongodb/contract/published_qe_catalog.py)
declares AWS placeholders. The live checks use the local provider and
require no key operations. The conditional cases retain their original
requirements.

### Validators and partial filters

The [model](mongo80/qe_validator.py) classifies each field against its
classic JSON schema or encrypted field map. The [source comparison](../../../tests/mongodb/contract/published_qe_validator.py)
requires all fourteen tests, including six automatic rejections for
comparisons against encrypted fields. The other eight programs run
with query analysis bypassed and check the resulting validators,
index filters and collection sets through an independent client.

For each of the six automatic rejection cases run a separate
[server control](interface.md#validator-and-partial-index-controls)
with query analysis disabled. Check only the server effect of that
operation on an empty collection. The automatic errors retain their
original prerequisites and have no live verdict.

The equality cases check literal lookup, replacement, deletion, missing
keys and alternate names. Automatic query rewriting has its own
conditional expectations. The explicit C API tests read the key by
alternate name, verify the full document, then select the key by UUID.
Passing an alternate name directly to explicit Indexed encryption is
a client error. Sending it unchanged in a collection's encrypted fields
is a server error. The latter leaves two state collections, which the
plain client enumerates. Raw storage checks use independently pinned
tags, never ciphertext captured from the application.

The bulk replacement cases distinguish the automatic test's error text
from the release check on a submitted batch of encrypted replacements.
The latter requires server error 72, no partial result, and no rows after
rejection. The success path checks all three decrypted rows as well as
their raw representation. Compaction checks the command generated by the
driver against the pinned public equality and range vectors. The API
input contains only the collection name. A separate callback records
success and counts for each command. The raw storage read and the
decrypted read after range compaction are independent obligations.

Provider contracts keep explicit fields, placeholders, omitted fields
and empty documents distinct. Configuration examples with no operations
have zero assertion sites. [Separate constructor histories](interface.md#provider-configuration-without-key-operations)
require successful creation and destruction for all three provider
shapes and check three omitted prerequisites. Nothing reads the
environment for credentials.
The C driver and the driver specification require masterKey for KMIP.
Two published create examples omit it. The projection records the C
path that still constructs a document containing the provider, while
the documented precondition remains independently testable.

Key creation that requires a successful KMS result uses the local provider.
The [failure experiments](interface.md#master-key-validation-before-transport)
use synthetic labels and a callback that always declines before transport.
Additional histories
check invalid master key options, retaining each current provider during
a two-key rotation, and the absence of partial writes on a missing
provider. The update matcher identifies each statement by its UUID,
then compares its submitted value with the corresponding stored record.
A fresh handle reads an independent public example after either branch.
These histories do not exercise any external provider.

Classic encryption examples cover deterministic and randomized values,
named providers, type admissibility, invalid schemas and query restrictions.
For the source case labeled null the supplied value is Boolean true.
Keep that literal and the source error intact. The explicit programs pass
actual null and Boolean values separately. A [plain storage control](interface.md#local-schemas-and-stored-bson)
checks the literal Boolean without a client schema. The 27 query and
schema restriction cases have 40 selected server operations. They
give no evidence of automatic rejection. The non-array update checks BadValue
against the 8.0 update unit test. The automatic test keeps its own text.

The [classic encryption CRUD model](mongo80/classic_crud.py) defines
plaintext state changes. [Local histories](mongo80/classic_live.py)
bind explicitly encrypted values and use automatic decryption. They
compare command events and the decrypted state, then require the
corresponding stored BSON through a separate client. The source
contracts preserve automatic analysis and the original provider where
required.

Nine [ordinary controls](interface.md#ordinary-operations-on-encrypted-documents)
cover the C argument check and eight server operations from the
remaining classic CRUD cases. Each compares the entire stored result.
The fixed operation identifier in the published interruption example
has no live counterpart.

[Collection creation](mongo80/qe_generated.py) models the observable
order of key creation, catalog changes and index creation. It checks
the returned options and the original options independently. In the
8.0 partial failure case a generated key and two supporting collections
survive the rejection. A second client reads both namespaces.

[Credential callbacks](mongo80/qe_credentials.py) exercise the local
provider with absent, empty, failing and successful callbacks. The
observer records call count, context identity and whether the input and
output were initially empty. An explicit key request cannot write on
failure. During automatic decryption, the pinned library requests
credentials after the application read and before any key lookup.
Further checks contrast disabled expiry with a one millisecond lifetime
and require the corresponding key reads on a separate client.

[Pooled decryption](mongo80/qe_pools.py) holds two application
clients concurrently and issues their reads in sequence. It checks
the origin of every started command, the first vault lookup, reuse
of the key and implicit session, and the exact set of session IDs
closed by each pool. The same history runs with a shared pool and
a separate key pool. The negative cases distinguish an incompatible
vault handle from duplicate enablement.

[Connection callback checks](mongo80/qe_connect.py) use a fixed
KMIP loopback address with a callback that always returns null.
The adapter requires that callback to be installed before accepting
the fixture. It creates no stream. Both option setters must retain
a copy after the caller destroys its handle. The checks require
host, port, context identity and the error setter's null result
on paths using that setter. The pinned library excludes KMIP from
transport retries. Check one invocation and an unchanged vault or
document. These checks make no claim about a successful KMIP
connection or credentials.

### Conditional case audit

[Conditional contracts](inventory/conditional.jsonl) supply the
preconditions, operations, results or errors, command expectations and
collection outcomes for all 375 conditional cases without a matching
deployment. [The audit](../../../tests/mongodb/contract/conditional.py)
checks source identity, file requirements and every operation, event
and outcome location. It rejects incomplete coverage and missing or
ambiguous links to local histories.

The check linked by `explicitHistory` exercises related operations with
the local provider or a separate client configuration. Multiple source
inputs can exercise one general obligation. A `controlHistory` covers
only the operation indexes in `controlOperations`. Neither linkage
changes the verdict for the original case. External providers remain
source-only. No credentials or service endpoints are needed by these
checks. The [schema histories](mongo80/classic_special.py) check
metadata lookup, explicitly supplied schema maps, the published binary
read cases and the unmodified stored documents.

### Version-specific encryption options

The driver library suite covers construction, nesting, copying and
destruction for the current string-query options and all 21 deprecated
text aliases. It exercises the allowed combinations of prefix, suffix
and substring with both sensitivity flags. The opaque handles expose
no getters for their contents. The checks assert successful allocation,
completion and lifetime ordering only.

The [8.0 catalog histories](mongo80/encrypted_catalog.py) independently
require rejection of those string query names and the retired range
preview spelling, both singularly and in an array. Each check verifies
that the data and state collection names are still unused.

For the current milestone record see [progress](progress.md).
