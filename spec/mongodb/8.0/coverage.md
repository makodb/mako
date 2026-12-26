# MongoDB 8.0 contract coverage

Snapshot `68262001dde20a9e`. Regenerate with `coverage --matrix`.
These counts describe generated checks. A verdict for an individual target requires a separate run.

Of 161 command pages, 154 have a required successful reply, 0 lack a raw example and 3 were removed.
Rejection cases alone cover 3 pages. Other checks without a required success cover 1.
Of 158 active commands, 158 have a required command error and 154 have both a required success and a required error. Item errors, command alternatives with a success branch and client-side rejections do not establish a command error.
No command is certified complete.

Separate [prerequisite contracts](prerequisites.md) contain 18 rules in 6 programs, with 36 command operations and 15 other observations. They are excluded from all scheduled counts and have no live verdicts. Use `export --prerequisites` for the canonical predicates.

## Release declarations

MongoDB 8.0.38 supplies 103 direct command declarations, 5 named requests and 1 argument options structure. 49 active pages have no direct IDL binding. The [inventory](inventory/declarations.jsonl) also identifies 9 command aliases, 53 reply bindings, 145 structures, 22 enumerations and 71 types.
Across those aliases and the deprecated shardcollection request name, 10 of 10 spellings occur as the literal first BSON key in requests requiring success. Each request counts once under the corresponding canonical command.

Of the command-specific input paths, 674 occur in a raw request requiring a successful command envelope, 14 occur only in other requests and 0 have no example. 56 paths are internal or ignored. 370 paths have no exact name match in the manual option and syntax ledgers. Neither path presence nor a successful envelope proves that the option took effect.
75 successful command-specific paths require an internal-client greeting in every positive witness. The detailed inventory marks these separately from fields explicitly declared internal or ignored. 4 paths require the private preset-router fixture for every positive example.

The release type audit covers 748 command and generic paths. It checks 150,266 values against declared BSON forms, enum literals, bounds and sourced value constraints. It leaves 0 values for unmodeled forms and 70,110 are explicitly ignored at this layer. These are value counts, including nested members and repeated uses.
Of 1668 values outside the declaration, 1666 occur in requests requiring a command error across 739 paths. A second declaration and an independent rejection check cover 2 other occurrences. An expected command error need not have been caused by a particular field. See the domain entry for each path in `coverage --details`. Its `customParsers` table gives the checked forms and sources for 23 additional BSON serializers. The `customValidators` table gives 9 named constraints.
Of the paths without a primary type rejection, 6 accept any BSON type and have a positive prediction for each of the 21 type tags, 2 are ignored by the declaration and 1 have a competing declaration. 0 remain open in this accounting. The type audit does not establish the full domain of custom validators.

The 14 paths without a successful command envelope have reviewed outcomes. Shutdown checks process exit for 2 options. The other 12 require a command error. These include the removed applyOps precondition, its three transaction fields, the retired encryption cache name, direct use of the temporary collection flag and six internal child session selectors. Each detailed entry identifies a rule and witness. The temporary flag also has a separate positive replay test.

Across generic request paths, 60 have a required success, 0 have other inputs only and 0 are absent. Use `coverage --command NAME` for release fields, provenance, type expressions, counts and a named witness. Generic fields have a separate list in the detailed report.

Of 512 command-specific reply paths, 401 are required on at least one successful response, 22 have only conditional positive checks, 25 are checked for omission only on success, 64 are under an explicitly forbidden parent, 0 occur only on other outcomes and 0 lack explicit checks.

Of 19 generic reply paths, 16 are required on at least one successful response, 1 have only conditional positive checks, 2 are checked for omission only on success, 0 are under an explicitly forbidden parent, 0 occur only on other outcomes and 0 lack explicit checks.

The 138 manual result rows refer to 145 reply paths. Of these, 143 are required on success, 2 have conditional positive checks, 0 have omission checks only on success, 0 have checks only on intermediate polls, 0 have other outcomes only and 0 lack checks. See `fields[].replyBindings` for the wire command, full path and example steps. Both lock queues and both replica set clocks have separate entries. Cleanup progress in the removeShard table belongs to transitionToDedicatedConfigServer.

These counts track named predicates in primary OP_MSG replies. An optional field, a possible alternative or an element of a possibly empty array gives no required-field credit. Children of an excluded field have no observations of their own. Empty reply declarations impose no field obligations through this inventory.

The [reply conditions](mongo80/reply_scope.py) link 25 conditional paths and 27 omission checks to 21 named rules. Of the remaining paths, 4 combine a required check in one context with a conditional or omission check elsewhere. Another 64 paths point to the excluded parent. Across the release and manual tables, 144 conditional field checks are scheduled. Inspect `scope` for the witness and its limits. The reference audit counts actual field presence separately.
The command list and IDL differ on Stable API membership for `bulkWrite`.

Strict v1 requests require success for 26/26 commands listed in the manual and 1/1 additional release commands. For 128/131 commands outside that set, a strict request requires APIStrictError (323). Each check uses the canonical command name. An unstable option on a listed command gives no command exclusion credit. See `strictAPI` in the command details for counts and example steps.

The pinned manual marks 3 commands as Atlas only, 5 as internal and 9 as deprecated. These notices can overlap removal and coverage status. Each notice links to its source.

## Command availability

The inventory classifies each page once, giving removal and specific prerequisites priority over general environment lists. Use `coverage --command NAME` for the cited fragments and the required raw outcomes in each tested profile. A listed edition does not establish permission, topology, feature configuration or success.

| Scope used for the reference checks | Pages |
|---|---|
| Enterprise auditing | 3 |
| config server transition | 2 |
| removed | 3 |
| search service | 3 |
| self-managed | 150 |

The following notices describe Atlas availability in the pinned pages, including retained historical pages. They give no credit for an Atlas execution. The three search commands use a private service peer. The auditing commands have rejection cases in Community and separate positive prerequisite programs.

| Atlas notice | Pages |
|---|---|
| Atlas only | 3 |
| all tiers | 59 |
| limited | 1 |
| limited on M0 and Flex | 6 |
| listed | 21 |
| unspecified | 8 |
| unsupported | 27 |
| unsupported on M0 and Flex | 35 |
| unsupported on M10+ | 1 |

The manual cites a missing `.txt` fragment for `abortMoveCollection`, `abortUnshardCollection`, `moveCollection`. Retain each original include alongside the reviewed `.rst` source.

## Deployment profiles

Standalone uses defaults. Configured uses explicit startup settings. Sampled-queries collects statistics on a private standalone with full sampling. Search-peer validates MongoDB with a loopback service returning scripted index receipts and hits. It provides no evidence for real index construction or ranking. Log-rename and log-reopen observe distinct private file destinations. TLS-files checks private loopback certificate replacement with no users or data. Certificate-users checks a local X.509 identity and read-only grants. Private-shutdown owns one process and its storage directory. Historical-series disables the TTL worker only for the published historical driver inputs. No-scripting disables server-side JavaScript. Replica uses one voting member. Voters uses three private data-bearing processes and needs persistent storage. The optional member-discovery history adds an arbiter to its own group. Await-commit uses five data members with one electable primary. Initial-sync uses two established members and one new nonvoting member. Preset-router enables test commands only on the private config shard and its router. Session-store shortens the logical session refresh period. Sampling uses a private replica with shorter sample refresh, write and retention intervals. Router adds a query router and one config shard. Two-shards uses a separate replica set and process for a second shard. Two-routers provides two routing addresses on a single config shard. Two-shard-routers combines two routing addresses and two voting shards. Shard-candidate restarts a private replica set in shard mode before admission. Secure requires TLS and access control. Recovery histories require persistent storage and are included in the totals. Shell calls exercise a published collection method. They receive no raw command, option or C event credit. The 8.0 OP_QUERY handshake exception is counted separately from OP_MSG operations. The private prepareTransaction fixture receives no public command credit. OP_MSG steps and C events count logical refreshes even when a server pushes a batch. See responseStreams in a target report for actual stream request and reply counts.

| Profile | Histories | With recovery | Public OP_MSG steps | Prepare steps | OP_QUERY handshakes | Shell calls | C calls | libmongocrypt contexts | Callback getters | Required C events | Optional C events | Unknown command controls |
|---|---|---|---|---|---|---|---|---|---|---|---|---|
| balanced-routers | 23 | 0 | 107 | 0 | 0 | 0 | 355 | 0 | 1028 | 55 | 0 | 0 |
| certificate-users | 34 | 0 | 158 | 0 | 0 | 0 | 124 | 0 | 0 | 85 | 0 | 0 |
| columnstore-enabled | 1 | 0 | 12 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 |
| compress-disabled | 48 | 0 | 112 | 0 | 0 | 0 | 496 | 0 | 0 | 96 | 0 | 0 |
| compress-snappy | 48 | 0 | 112 | 0 | 0 | 0 | 496 | 0 | 0 | 96 | 0 | 0 |
| compress-snappy-zlib | 48 | 0 | 112 | 0 | 0 | 0 | 496 | 0 | 0 | 96 | 0 | 0 |
| compress-snappy-zstd | 48 | 0 | 112 | 0 | 0 | 0 | 496 | 0 | 0 | 96 | 0 | 0 |
| compress-zlib | 48 | 0 | 112 | 0 | 0 | 0 | 496 | 0 | 0 | 96 | 0 | 0 |
| compress-zstd | 48 | 0 | 112 | 0 | 0 | 0 | 496 | 0 | 0 | 96 | 0 | 0 |
| compress-zstd-zlib | 48 | 0 | 112 | 0 | 0 | 0 | 496 | 0 | 0 | 96 | 0 | 0 |
| compute | 23 | 0 | 36 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 |
| configured | 2 | 1 | 30 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 |
| depth-hundred | 8 | 0 | 38 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 |
| depth-minimum | 4 | 0 | 12 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 |
| historical-series | 1 | 0 | 0 | 0 | 0 | 0 | 6 | 0 | 0 | 6 | 0 | 0 |
| key-vault-replica | 145 | 0 | 4 | 0 | 0 | 0 | 1843 | 0 | 48 | 470 | 0 | 0 |
| key-vault-write-concern | 10 | 0 | 4 | 0 | 0 | 0 | 190 | 0 | 0 | 60 | 0 | 0 |
| log-rename | 29 | 0 | 96 | 0 | 0 | 0 | 41 | 0 | 0 | 41 | 0 | 0 |
| log-reopen | 28 | 0 | 97 | 0 | 0 | 0 | 40 | 0 | 0 | 40 | 0 | 0 |
| no-scripting | 7 | 0 | 19 | 0 | 0 | 0 | 6 | 0 | 0 | 6 | 0 | 0 |
| oidc-local-peer | 20 | 0 | 0 | 0 | 0 | 0 | 163 | 0 | 142 | 21 | 0 | 0 |
| ping-both | 7 | 0 | 0 | 0 | 0 | 0 | 7 | 0 | 0 | 7 | 0 | 0 |
| ping-snappy | 10 | 0 | 0 | 0 | 0 | 0 | 10 | 0 | 0 | 10 | 0 | 0 |
| preset-router | 2 | 0 | 50 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 |
| private-shutdown | 7 | 1 | 22 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 |
| queryable-encryption | 320 | 0 | 4 | 0 | 0 | 0 | 6949 | 41 | 214 | 2439 | 0 | 0 |
| rank-fusion | 67 | 0 | 183 | 0 | 0 | 0 | 146 | 0 | 0 | 150 | 0 | 0 |
| replica | 2128 | 8 | 9446 | 0 | 0 | 9 | 10148 | 0 | 769 | 6253 | 22 | 0 |
| replicated-record-ids | 2 | 0 | 27 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 |
| router | 682 | 0 | 6506 | 25 | 0 | 0 | 1501 | 0 | 24 | 1035 | 2 | 0 |
| sampled-queries | 10 | 0 | 96 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 |
| sampling | 3 | 0 | 35 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 |
| search-peer | 43 | 0 | 208 | 0 | 0 | 0 | 119 | 0 | 0 | 119 | 0 | 0 |
| secure | 46 | 0 | 99 | 0 | 0 | 0 | 313 | 0 | 0 | 250 | 0 | 0 |
| secure-replica | 54 | 0 | 10 | 0 | 0 | 0 | 1705 | 0 | 0 | 1309 | 0 | 0 |
| secure-router | 4 | 0 | 10 | 0 | 0 | 0 | 130 | 0 | 0 | 126 | 0 | 0 |
| session-store | 16 | 1 | 122 | 0 | 0 | 0 | 36 | 0 | 0 | 16 | 0 | 0 |
| shard-candidate | 10 | 0 | 160 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 |
| standalone | 12779 | 29 | 38116 | 0 | 6 | 1 | 45301 | 0 | 7272 | 34338 | 1 | 114 |
| tls-files | 6 | 0 | 39 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 |
| two-routers | 87 | 0 | 90 | 0 | 0 | 0 | 1497 | 0 | 174 | 575 | 0 | 0 |
| two-shard-routers | 9 | 0 | 105 | 0 | 0 | 0 | 228 | 0 | 0 | 102 | 0 | 0 |
| two-shards | 394 | 47 | 12179 | 0 | 0 | 0 | 1417 | 0 | 0 | 1034 | 0 | 0 |
| voters | 74 | 2 | 1191 | 7 | 0 | 0 | 732 | 0 | 158 | 103 | 2 | 0 |

### Source questions

Of 117 original questions, 117 have [recorded decisions](reviews.json) and 0 remain open. 0 new questions are open. A decision identifies the applicable rule. Its live result is recorded separately.
The ledger retains 59 primary rules after 96 missed checks at their cited audits. These decisions explain which requirement to keep. They provide no passing credit and do not replace independent comparisons.

- `api.count_ignored` has 1 independent public check alongside `api.unstable_read`. The release labels count.fields both unstable and ignored for backward compatibility. Test discard before strict validation independently of rejection under version one.
- `api.count_metadata` has 2 independent public checks alongside `api.unstable_read`. The release describes mirrored and sampleId as annotations. Test whether the unversioned read result carries over to strict v1 while retaining the unstable field rule.
- `api.count_schema` has 1 independent public check alongside `api.unstable_read`. An encryption schema without the namespace has a release-specific rejection. Test schema validation before strict API field exclusion.
- `api.exchange_precedence` has 4 independent public checks alongside `api.exchange_external`. The release test accepts codes 2 and 323 on a strict external exchange. Its explanation says the BadValue check runs first. Retain the allowed set and check that narrower claim independently for the two producer shapes.
- `api.exchange_unstable` has 2 independent public checks alongside `api.exchange_internal`. The response comment calls exchange unstable while the explicit request field and structure are marked stable. Apply the strict exclusion reading separately to the same internal producer result. Ordinary clients still face the external restriction.
- `api.more_admitted` has 2 independent public checks alongside `api.unstable_more`. The API continuation test expects a successful getMore for matched settings. Extending that to typed replication metadata would admit these requests. Keep the unstable field rejection as the primary prediction and apply the ordinary batch rules independently.
- `api.more_closed` has 2 independent public checks alongside `api.strict_more`. The published continuation example exhausts a cursor on the partial batch and then reuses the ID. Apply this postcondition only as a second predicate for the reading in which the first request returned all remaining documents.
- `api.primary_execution` has 1 independent public check alongside `api.primary`. The manual, version list and declaration support strict refusal. A separate application of the ordinary move postcondition tests what happened if the command executed. It grants no admission to version one.
- `api.primary_moved` has 1 independent public check alongside `api.unchanged`. A projected read is the ownership test independently of command status. Keep the old assignment after refusal and test the new assignment under execution. The unversioned control and its read remain unconditional.
- `api.required` has 4 independent public checks alongside `api.missing`. The manual gives InvalidOptions (72) for true flags without apiVersion. The 8.0.38 parameter tests require 4886600. Check the numeric release error, the public error and the absence of effects independently.
- `api.schema_strict_first` has 3 independent public checks alongside `api.schema_required`. The state name has an unstable declaration. The array is required in the same object. Evaluate both API exclusion and missing-field diagnostics on the same strict request because the declarations give no order for these checks.
- `arithmetic.keyed` has 75 independent public checks alongside `arithmetic.plan`. The permissive setting allows fallback. The 8.0.38 lookup tests select IDHACK for a non-simple projection on an exact key. Check for this stage independently of the slot-based eligibility requirement. Separate scans and singleton groups test the same computations.
- `backup.all` has 2 independent public checks alongside `backup.all_filtered`. The index build helper selects one operation by ID with $all true and the raw tenant command selects only inserts. Apply the filter to the expanded inventory. Retain the manual override prediction for the unused namespace and for absent inserts.
- `backup.binary_inventory` has 2 independent public checks alongside `backup.option_type`. The two Boolean options affect different things. Retain the rejection and compare only the unfiltered nonempty list and empty namespace result from the corresponding controls. Separate authenticated cases test access rights.
- `backup.binary_lock` has 2 independent public checks alongside `backup.option_type`. The field table requires Boolean lock and integer timeout. Compare each result with that of the enabled control without admitting binary to either type or inferring a coercion.
- `backup.field_lock` has 1 independent public check alongside `backup.field_type`. The field table gives an integer duration. Keep the string rejection. The documented first acquisition still defines a specific count to test if the command takes effect.
- `backup.syntax_lock` has 1 independent public check alongside `backup.syntax_type`. The syntax uses the shorter name. An ordinary first lock has the same observable count whether or not the server recognizes a timeout. Preserve both the type and contention requirements.
- `balance.no_session` has 4 independent public checks alongside `balance.post_abort`. The manual describes inactive sessions holding transactional locks. The release test measures completion using the router abort counter, without asserting immediate removal from the session listing. Test that stronger interpretation independently after the count changes.
- `bits.decoded` has 60 independent public checks alongside `bits.legacy`. The manual numbers bits by the lowest addressable BinData byte. The release example supplies a subtype 2 mask containing its four-byte length. Use the byte sequence written after the tag. The public binary accessor instead returns a span that skips the length. Check this reading on the same fields and masks.
- `block.release` has 3 independent public checks alongside `block.mismatch`. The IDL requires the original reason for release. An omitted reason uses Unspecified. Test explicit and implicit conflicts and matching release. Preserve the omitted-reason prediction independently.
- `bucket.additions_neighbors` has 80 independent public checks alongside `bucket.neighbors`. The 8.0 manual gives R80 an exceptional limit of 10.3. The additions to R40 start at 1.03 and repeat at 10.3. Test the addition column on all eighty integer midpoints.
- `bucket.additions_precision` has 2 independent public checks alongside `bucket.precision`. The 8.0 manual gives R80 an exceptional limit of 10.3. The additions to R40 start at 1.03 and repeat at 10.3. Compare the unscaled partition with the same finite tolerance.
- `bucket.additions_scaled` has 2 independent public checks alongside `bucket.scaled`. The 8.0 manual gives R80 an exceptional limit of 10.3. The additions to R40 start at 1.03 and repeat at 10.3. Compare whole buckets after scaling the keys by ten thousand.
- `bucket.coefficient` has 40 independent public checks alongside `bucket.decade`. The published rounding tests compare scaled values within an absolute tolerance. Separately test the exact binary64 scaling of the smallest integral coefficient table at every nominal edge.
- `bucket.element` has 1 independent public check alongside `bucket.arrays`. The manual refers to sort for array keys. Ascending field order selects the minimum element, while canonical expression comparison uses whole arrays. Compare both readings using distinct minima, equal bucket sizes and whole boundaries.
- `bucket.integer_scale` has 22 independent public checks alongside `bucket.precision`. The manual describes multiplication by powers of ten. Treat the normalized table as integers with a shared scale. Compare the resulting exact binary products separately from the published tolerance.
- `bucket.r40_formula` has 224 independent public checks alongside `bucket.r40_nominal`. The manual expresses Renard members as rounded geometric roots. Compare three significant digits to the two dated R40 columns at every distinguishable boundary.
- `bucket.r80_revision` has 16 independent public checks alongside `bucket.r80_archive`. The two published revisions differ in one member of the additional R80 column. The manual specifies a limit of 10.3 and leaves the interior coefficients unspecified. Compare both fixed tables on the same responses.
- `bucket.root_series` has 15 independent public checks alongside `bucket.series`. The manual names standard series and describes their construction from rounded roots. The preferred-number tests require successive boundaries but do not enumerate them. Test the rounded-root construction separately wherever it changes the complete prediction.
- `bulk.replace_image` has 2 independent public checks alongside `bulk.null_id`. The third model repeats the second replacement without an identifier. Only the interpretation of modification differs between the counts. The null upsert at index zero remains required by both.
- `cache.version` has 6 independent public checks alongside `cache.version_tag`. The release cache tests identify both engines by string tags. Enforce this type in addition to comparing against the numeric prototypes.
- `calendar.signed_seconds` has 16 independent public checks alongside `calendar.unsigned`. The 8.0.38 OID deserialization test reads 0xdeadbeef as a signed int32. A separate release test requires equivalent dates and ObjectIds in calendar expressions. Extend that test to high-bit seconds while preserving the driver standard's unsigned requirement.
- `calendar.z_alternative` has 42 independent public checks alongside `calendar.z_option`. The manual names Z explicitly for dateFromString. Other date operators give an Olson name or a signed offset. Compare the narrow and extended grammars separately on each command. A trailing Z in a timestamp is distinct from the zone option.
- `capacity.depth_excess` has 12 independent public checks alongside `capacity.depth_storage`. The server parameter declaration specifies a default absolute depth of 200. Reserve 20 levels for command and system use. The release storage test excludes empty leaves. Verify default, minimum and manual-bound deployments. Preserve the stricter manual rejections and the corresponding unchanged-document predictions on the original writes.
- `capacity.depth_root` has 8 independent public checks alongside `capacity.depth_storage`. The server parameter declaration specifies a default absolute depth of 200. Reserve 20 levels for command and system use. The release storage test excludes empty leaves. Verify default, minimum and manual-bound deployments. Preserve the stricter manual rejections and the corresponding unchanged-document predictions on the original writes.
- `capped.exempt` has 1 independent public check alongside `capped.scan`. The release checks a tailable capped filter and the ordinary scan ban. Exercise both alongside empty and indexed controls, then disable the parameter and require the filtered document. Keep the manual exemption as a separate prediction.
- `catalog.drop_star_array` has 12 independent public checks alongside `catalog.wildcard_effect`. Only a scalar wildcard has documented remove-all semantics. The array rule and the rollback test require IndexNotFound for a missing name. Retain that requirement and verify the catalog even after a contrary success. Check both orders on the standalone, two owners and the router. No authority establishes a special array position.
- `client.analysis_integer_example` has 1 independent public check alongside `client.analysis_args_type`. The declaration and the C API require strings. The spawning prose shows a numeric second argument. Check that reading independently from the typed rejection.
- `client.assignment_twice` has 3 independent public checks alongside `client.assignment_preserved`. Read the full postimage on the C path using only the original inputs. The earlier server result provides neither the date nor the counter.
- `client.backup_acquire` has 2 independent public checks alongside `client.backup_type`. The same simple client call must preserve the string under either interpretation. Verify the complete first lock response separately from the typed rejection.
- `client.backup_control` has 4 independent public checks alongside `client.backup_option`. The database command event must carry the actual binary argument. Separately test the enabled result for each original control, with no credit toward the public type restriction.
- `client.batch_bulk_large_c` has 1 independent public check alongside `client.batch_single_write`. The general single-write exception and the pinned C client bulk operation check predict opposite results. Compare the local size error and absence of any command separately.
- `client.batch_schema_warning` has 2 independent public checks alongside `client.batch_local_schema`. The driver rule requires a warning for a local schema without encrypted fields. Observe diagnostics independently of the success of each write.
- `client.bits_decoded` has 60 independent public checks alongside `client.bits_legacy`. A C caller reading subtype 2 data sees just its payload. The BSON writer and the release query example include a second length in the bytes after the subtype. Test the resulting two ordered selections against the same find and monitor event.
- `client.block_release` has 1 independent public check alongside `client.block_mismatch`. The same reason requirement applies to the monitored command. Preserve the published omission claim and prove that ordinary writes stay blocked until a matching release, after which exactly one update takes effect.
- `client.bucket_additions_neighbors` has 80 independent public checks alongside `client.bucket_neighbors`. The C collection aggregate must preserve the marked selection and check the independent series on that cursor. Test the addition column on all eighty integer midpoints.
- `client.bucket_additions_precision` has 2 independent public checks alongside `client.bucket_precision`. The C collection aggregate must preserve the marked selection and check the independent series on that cursor. Compare the unscaled partition with the same finite tolerance.
- `client.bucket_additions_scaled` has 2 independent public checks alongside `client.bucket_scaled`. The C collection aggregate must preserve the marked selection and check the independent series on that cursor. Compare whole buckets after scaling the keys by ten thousand.
- `client.bucket_coefficient` has 40 independent public checks alongside `client.bucket_decade`. The published rounding tests compare scaled values within an absolute tolerance. Separately test the exact binary64 scaling of the smallest integral coefficient table at every nominal edge.
- `client.bucket_element` has 1 independent public check alongside `client.bucket_arrays`. Check the same two array orderings on complete C cursor results, without changing the event or readback.
- `client.bucket_integer_scale` has 22 independent public checks alongside `client.bucket_precision`. Apply integer coefficient scaling to the C cursor independently of the tolerance check, with the same monitored command and pushed identifiers.
- `client.bucket_r40_formula` has 224 independent public checks alongside `client.bucket_r40_nominal`. The manual expresses Renard members as rounded geometric roots. Compare three significant digits to the two dated R40 columns at every distinguishable boundary.
- `client.bucket_r80_revision` has 16 independent public checks alongside `client.bucket_r80_archive`. The two published revisions differ in one member of the additional R80 column. The manual specifies a limit of 10.3 and leaves the interior coefficients unspecified. Compare both fixed tables on the same responses.
- `client.bucket_root_series` has 15 independent public checks alongside `client.bucket_series`. Use the same monitored pipeline, stored inputs and C cursor to distinguish the nominal preferred values from the manual root formula.
- `client.bulk_first_error_261` has 2 independent public checks alongside `client.bulk_split_errors`. The bulk specification merges batches and requires a known success to be reported. The C driver uses the batch-local index of the first ordered error to decide whether to keep a result but offsets the public error key. Require each interpretation separately for an error at the start of the second batch.
- `client.bulk_replace_image` has 2 independent public checks alongside `client.bulk_null_id`. The verbose result getter copies each item count. Compare the two total modification counts with and without that getter returning individual results.
- `client.bulk_size_261` has 4 independent public checks alongside `client.bulk_size`. The batching specification retains the accumulated namespace size. The pinned driver guard adds only a new namespace for the current candidate. Check both sequences of monitored commands on the same call and require the same global result.
- `client.chunk_size` has 5 independent public checks alongside `client.range_size`. The generic C command exposes the server reply. Require the exact numeric MiB value through the C interface and retain the documented integer encoding as an independent test.
- `client.codec_ping_example` has 1 independent public check alongside `client.codec_ping`. The fourth example shows zlib decompression while its server setup enables only Snappy. Evaluate the literal example separately from the normative common-codec rule and repeat with both codecs enabled.
- `client.complete_short_year` has 3 independent public checks alongside `client.disputed_date`. Check the short-year hypothesis on the monitored command result. An equal timestamp or a successful item has a different C outcome from a command failure or indexed item error.
- `client.concern_count_reset` has 2 independent public checks alongside `client.concern_read_reset`. The count methods use the read command path where an empty parsed option and an absent option both select the default from the collection. The cross-driver override rule requires the empty document on the wire.
- `client.concern_cursor_empty` has 2 independent public checks alongside `client.concern_reader`. The default omission rule permits a successful read without the field. The C cursor parser instead requires a string level for a supplied document, including the empty document. Check the local error before any command.
- `client.concern_cursor_reset` has 2 independent public checks alongside `client.concern_read_reset`. The read concern specification requires an explicit empty override. The cursor option parser still requires a level, even when the collection already has one. Check both predictions on the same call.
- `client.count_ignored` has 1 independent public check alongside `client.strict_read`. The ordinary command API must transmit the field and the strict version. Discard on the server would then expose a successful count and no client error.
- `client.count_metadata` has 2 independent public checks alongside `client.strict_read`. The release describes mirrored and sampleId as annotations. Test whether the unversioned read result carries over to strict v1 while retaining the unstable field rule.
- `client.count_schema` has 1 independent public check alongside `client.strict_read`. An encryption schema without the namespace has a release-specific rejection. Test schema validation before strict API field exclusion.
- `client.cover_any_order` has 60 independent public checks alongside `client.cover_examine`. The all-fields reading predicts equivalent work for either index order. Preserve that initial prediction when the point predicate omits the first field. The prefix-based reading predicts a full fetch.
- `client.cover_independent` has 12 independent public checks alongside `client.cover_key`. The ordinary field projection omits a missing component. Retain this reading on the same matched row as the SERVER-23229 covered-key example.
- `client.cover_nonprefix` has 12 independent public checks alongside `client.cover_document`. The initial prediction treats an index containing both fields as sufficient to return a key even with no predicate on the prefix. Compare that prediction against the document result.
- `client.crud_aggregate_deadline` has 2 independent public checks alongside `client.crud_aggregate_await`. The CRUD aggregate declaration recommends sending the value on continuations even for an ordinary cursor. The C implementation gates it on both tailable and awaitData. Compare both schedules on the same command sequence and distinguish the recommendation from a mandatory field.
- `client.crud_sort_item` has 1 independent public check alongside `client.crud_many_sort`. The updateMany reference describes an array of write errors or concern errors for a server error. The release handles a rejected command through errorReplies separately. Test the item interpretation on that rejection while retaining a true item-error control for the unbound array identifier.
- `client.cursor_adjusted` has 6 independent public checks alongside `client.cursor_limit`. CRUD requires increasing an equal batch size. The C collection helper forwards options and its cursor loop schedules a final getMore if needed. Check the different event and cleanup requirements on the same helper result, including empty input.
- `client.cursor_role_direct` has 29 independent public checks alongside `client.cursor_role_state`. connectionStatus refers both to granted roles and to current roles. The release example requires each assigned role to be present. Use the expanded role graph from usersInfo and the inheritance rules for the complete role set. Preserve direct assignments as a separate prediction on the same connection when they differ.
- `client.directed_type` has 24 independent public checks alongside `client.directed_value`. BSON distinguishes a Decimal128 result from a double in both database replies and drained collection cursors. Require the same requests and complete success on the type and value comparisons.
- `client.distinct_independent` has 8 independent public checks alongside `client.distinct_indexed`. The release test records six index exceptions to the ordinary distinct result. Preserve its unindexed expectation on the very same reply to measure when index independence fails.
- `client.exchange_precedence` has 4 independent public checks alongside `client.stable_exchange`. The release assertion allows two codes. Its explanation predicts BadValue first. Apply both checks separately to the command reply and public C error.
- `client.faas_service_only` has 4 independent public checks alongside `client.faas_function`. Automatic monitoring uses the provider detector. The public handshake table lists two Google markers and the pinned C release checks only K_SERVICE. Compare both monitoring predictions on the same process with FUNCTION_NAME alone.
- `client.find_strict_document` has 7 independent public checks alongside `client.find_documents`. Apply the document-only prediction independently to the C simple command. Check the null in the started event and the matching TypeMismatch codes in the reply and the driver error.
- `client.generic_sequences` has 8 independent public checks alongside `client.generic_body`. OP_MSG requires document sequences for multi-entry bulk writes. RunCommand describes forwarding a caller's command without inspecting its fields. Test whether the batch rule extends to explicit write arrays submitted through the generic command API. Both readings preserve the caller's BSON.
- `client.grid_entire_download` has 20 independent public checks alongside `client.grid_copy_blocks`. The public download helper promises the full contents on success. The pinned copy loop tests for a negative result only and moves to the next block on a positive short write. Check both contracts on the same destination and read the stored file again.
- `client.grid_files_status_api` has 16 independent public checks alongside `client.grid_files_status_261`. The generic stream contract requires zero on success and minus one with errno on failure. Both GridFS callbacks directly return the file save boolean and the buffered stream forwards that integer. Check stored records and errors independently for successful and rejected updates.
- `client.grid_metadata_261` has 4 independent public checks alongside `client.grid_metadata_absent`. The GridFS upload contract requires omission when metadata is absent. The 2.6.1 stream creation path copies the initialized options metadata and the save path writes an empty document. Compare the same stored row and keep explicit empty and nonempty inputs as controls.
- `client.grid_no_delete` has 11 independent public checks alongside `client.grid_live_abort`. The public specification distinguishes insert rejection from an aborted source. The pinned helper invokes abort inside its copy loop but preserves orphaned chunks on close. Check the command sequence independently from the stored rows.
- `client.grid_nonempty` has 2 independent public checks alongside `client.grid_catalog_probe`. The driver specification tests for an empty files collection. The C probe filters for an identifier equal to one. Measure whether any index work follows when an existing file has a different identifier.
- `client.grid_other_length` has 2 independent public checks alongside `client.grid_length_reader`. A positive integral Decimal128 byte count is an alternative numeric representation of the same length. Contrast the required file download with the C length accessor's zero default, including whether it queries any chunks.
- `client.grid_other_size` has 36 independent public checks alongside `client.grid_size_reader`. The GridFS specification requires support for numeric widths in old records. The pinned C bucket reader accesses chunkSize as Int32. Test a successful open and the typed reader rejection on the same lookup.
- `client.grid_preserve_prefix` has 11 independent public checks alongside `client.grid_abort_rows`. Without further writes, accepted chunks should survive an insert error. The 2.6.1 abort path deletes only the failed file's chunks. A first-insert rejection can satisfy the state predicate despite a forbidden delete. A final short chunk rejected during close is an independent control.
- `client.grid_unique` has 1 independent public check alongside `client.grid_catalog_probe`. The specified chunks index is unique. The C helper checks its key pattern only. Compare creation events when a basic index with that pattern already exists.
- `client.grid_unique_read` has 1 independent public check alongside `client.grid_catalog_read`. The unique constraint in the GridFS specification and the key-only check in C predict different catalogs. A separate control adds the unique index under a distinct name.
- `client.handoff_repeat` has 2 independent public checks alongside `client.handoff_token`. The recovery router test rejects an empty token with NoSuchTransaction. Check the most recently delivered document before selecting the repetition predicate. Keep unconditional repeat success independently scored and verify exactly one transfer after either branch.
- `client.handshake_agent_release` has 27 independent public checks alongside `client.handshake_agent`. The public agent identification table requires the first populated match. The C release serializes only provider and container fields. Evaluate both expectations on the initial handshake.
- `client.handshake_gcp_release` has 1 independent public check alongside `client.handshake_function_name`. The public table accepts either GCP signal. The C release reads K_SERVICE only. Keep both conditions on the same observed handshake.
- `client.hash_binary_scope` has 1 independent public check alongside `client.diagnostic_pair`. The manual gives omission and empty arrays the same scope. Test that scope separately for an input outside the array type without relaxing the rejection rule.
- `client.id_restriction` has 2 independent public checks alongside `client.id_dotted`. The server field-name assertions and the driver's insertOne example both admit the literal dotted identifier. The general restrictions still predict an item error. Score both the failure and empty collection predictions independently. Check the direct, nested and non-identifier dollar cases separately.
- `client.index_refusal` has 2 independent public checks alongside `client.index_selector`. Both driver API shapes reserve the star for dropping multiple indexes. The C helpers take a single string and the pinned implementation passes that string through. Test the local rejection independently of command success and inspect the catalog after the call.
- `client.input_year_equivalent` has 3 independent public checks alongside `client.input_year_controls`. Check the corresponding server interpretation through the monitored C aggregate. Require identical request events, controls and row order on the two readings.
- `client.input_zone_equivalent` has 9 independent public checks alongside `client.input_zone_controls`. Check the corresponding server interpretation through the monitored C aggregate. Require identical request events, controls and row order on the two readings.
- `client.key_context_base` has 4 independent public checks alongside `client.key_context`. The public libmongocrypt header lists the four base names for the KMS provider getter. The linked release returns the provider identifier including its configured name. Check both readings on the same pending context for each named provider, before any network request.
- `client.kms_tls_message` has 4 independent public checks alongside `client.kms_tls_required`. The published TLS requirement gives a distinct message for disabling TLS. C rejects the option name via its general prohibition before processing the value.
- `client.limit_effect` has 3 independent public checks alongside `client.option_pair`. The simple command helper must preserve the submitted BSON. Compare the complete started events, call statuses and individual replies for the execution reading. The original error and readbacks still have their own verdicts.
- `client.limit_open` has 3 independent public checks alongside `client.limit_batches`. The published four-row example predicts a live id on a full continuation at the limit. The C loop follows the actual id. In the open case the release calculation asks for one last document and must obtain no more rows.
- `client.manual_leading` has 8 independent public checks alongside `client.round_leading`. The monitored cursor checks the two rounding interpretations on the same reply. The full event sequence and both numerical controls must pass under either interpretation.
- `client.manual_width` has 2 independent public checks alongside `client.round_width`. The monitored cursor checks the two rounding interpretations on the same reply. The full event sequence and both numerical controls must pass under either interpretation.
- `client.map_finalizer` has 1 independent public check alongside `client.map_null`. On the same simple C call check both the declared nullable finalizer and the failure implied by a strict reading of the manual. Require the original BSON null in the event.
- `client.merge_envelope` has 1 independent public check alongside `client.merge_type`. The C driver defines a mapping for missing error codes. Compare the full server error fields on the very same C result.
- `client.modulus_rejection` has 24 independent public checks alongside `client.arithmetic_zero`. The database helper must report the server failure with the same numeric code. This obligation has no dependency on which engine handled the projection. Its binding is private to the comparison on the single C result.
- `client.monitor_single_unknown` has 1 independent public check alongside `client.monitor_error_change`. The earlier timeout test counts every change ending in Unknown and requires one. The C driver includes error equality in its description comparison. Keep the exact test on the same snapshot even if two failed heartbeats carry distinct errors and the second transition begins in Unknown.
- `client.more_admitted` has 4 independent public checks alongside `client.strict_cursor`. The corresponding C predicates require the same replies and a server error on the request after exhaustion. A secondary observation checks the int64 ID type locally. The primary observation retains exact identity against the opening result.
- `client.numeric_spelling` has 1 independent public check alongside `client.nonfinite_text`. Compare the returned C cursor rows with the narrower documented grammar separately from the release spellings. Require the same aggregate command.
- `client.oid_signed_seconds` has 7 independent public checks alongside `client.oid_unsigned`. Distinguish libbson's unsigned local timestamp accessor from the independently predicted server expression results on the C aggregate cursor. Both readings require the same command event sequence.
- `client.optional_catalog` has 1 independent public check alongside `client.schema_limits`. The optional type interpretation predicts a catalog entry preserving the supplied path and key id, with no synthesized type or queries.
- `client.optional_type` has 1 independent public check alongside `client.schema_limits`. The public creation grammar requires a named type. The release marks the type optional. Check the latter independently for a field without queries.
- `client.overflow_type` has 12 independent public checks alongside `client.overflow_value`. The BSON width can be checked directly in the aggregate cursor rows or database command result. Retain the monitored events and verify the truncation and every other result in each comparison.
- `client.pattern_survives` has 6 independent public checks alongside `client.owner_closed`. In the release IDL users and roles carry impersonation context. A pattern with neither an lsid nor a uid has no identity restriction. Verify both cursor errors, preserve the manual survival checks and separately require a scoped kill by account uid with a different-database control.
- `client.payload_equality` has 10 independent public checks alongside `client.schema_types`. Both equality test tables forbid five additional types beyond the manual configuration exclusions. Check independently whether the restriction also applies at creation. Preserve the primary schema prediction.
- `client.payload_equality_absent` has 10 independent public checks alongside `client.schema_types`. Both equality test tables forbid five additional types beyond the manual configuration exclusions. Check independently whether the restriction also applies at creation. Require an empty catalog for the rejected owner.
- `client.payload_unindexed` has 4 independent public checks alongside `client.schema_types`. The automatic operation rules exclude four value types. The release permits JavaScript with scope when unindexed. Check independently whether the restriction also applies at creation. Preserve the primary schema prediction.
- `client.payload_unindexed_absent` has 4 independent public checks alongside `client.schema_types`. The automatic operation rules exclude four value types. The release permits JavaScript with scope when unindexed. Check independently whether the restriction also applies at creation. Require an empty catalog for the rejected owner.
- `client.positive_skip` has 2 independent public checks alongside `client.constraint_zero`. The 8.0.38 command test requires all twenty rows after a zero skip. Keep the positive count restriction in the manual as an independent rejection on the same command.
- `client.present_clear` has 10 independent public checks alongside `client.null_clear`. The driver reports modifiedCount from nModified. Keep both readings of the already-null clear, including update_many over different kinds of addressed and missing paths.
- `client.primary_execution` has 2 independent public checks alongside `client.primary_move`. Use the C event to verify the version and both flag values or omissions. The call and reply can meet ordinary move requirements while the primary strict exclusion still fails.
- `client.primary_moved` has 2 independent public checks alongside `client.primary_read`. The second client carries no API declaration. Its unchanged query can distinguish refusal from a completed transfer without using any part of the move reply.
- `client.profiling` has 2 independent public checks alongside `client.profile_result`. On simple commands preserve the published no-note interpretation as a comparison. Verify transmission, success and prior settings including the release note on each affected reply.
- `client.promoted_size` has 5 independent public checks alongside `client.removable_size`. The removable sum test checks the width after adding and removing each input. Score the public promotion rule independently for small long values and the signed lower boundary.
- `client.redundant_utc` has 6 independent public checks alongside `client.disputed_date`. Check the same raw command result for a successful parse under the UTC equivalence hypothesis, leaving the error channel obligations in place.
- `client.replace_image` has 4 independent public checks alongside `client.replace_input`. The collection helper copies the command count. Apply both interpretations at the C call and observe the order of the submitted document independently.
- `client.replace_octets` has 1 independent public check alongside `client.replace_unicode`. Check the C cursor independently under the byte interpretation of the empty ASCII example. The event and stored input rows are fixed in both interpretations.
- `client.required_bounds` has 4 independent public checks alongside `client.schema_limits`. The manual requires bounds for decimal and double. The release and C fixtures include ranges with no bounds or precision. Retain both requirements on the same request.
- `client.role_missing_edge` has 2 independent public checks alongside `client.role_members`. The database command API exposes the server result. When scoring the missing-edge interpretation, require a monitored success and no driver error.
- `client.route_integer` has 7 independent public checks alongside `client.route_size`. The cluster catalog has a numeric range size in the release checks. Keep an independent prediction of the integer form in the manual on the C command result as on the corresponding raw query.
- `client.router_map` has 1 independent public check alongside `client.router_addresses`. The field name restriction applies even if two roles have identical mappings. Retain the unique-name requirement and flag every duplicate. Validate the exact graph independently on all original name and value pairs, without converting repeated names to a dictionary.
- `client.sample_cutoff_equal` has 2 independent public checks alongside `client.sample_plan`. The manual requires a scan when any of the listed conditions fails. A separate note describes sorting above five percent. Check the converse of that note at equality as a hypothesis only. Neither release example settles equality. Preserve the strict prediction.
- `client.sample_local_equal` has 1 independent public check alongside `client.sample_local_plan`. The manual requires a scan when any of the listed conditions fails. A separate note describes sorting above five percent. Check the converse of that note at equality as a hypothesis only. Neither release example settles equality. Preserve the strict prediction.
- `client.sample_view_inline` has 3 independent public checks alongside `client.sample_view_scan`. The sampling page says every view scans. The view page permits optimizing the combined pipeline. The release tests show that an empty definition and an empty filter both preserve all rows. Compare the two plans only for those definitions. Keep the selective filter as a separate scan control.
- `client.schema_strict_first` has 3 independent public checks alongside `client.strict_schema`. Both readings use the same monitored command and differ only in the C server error and reply required for an optional name without the array.
- `client.search_positions` has 3 independent public checks alongside `client.search_empty`. The release checks a slice equivalence and excludes nonempty matches starting at the upper bound. Compare starts on code points with the closed interval extension on identical empty-needle searches. Neither example directly specifies the final position on a nonempty string.
- `client.session_fork_prune` has 2 independent public checks alongside `client.session_fork_reuse`. The parent schedules in session tests 12 and 13 expect reuse without using the session. C resets only the child but can discard an unused session on return in either process. Retain the literal parent comparisons and repeat both schedules with a monitored parent ping before the fork.
- `client.session_pattern` has 1 independent public check alongside `client.session_selector`. The driver sends this command without completing a session identifier inside its payload. Reject an incomplete selector and accept the corresponding complete one. Preserve the independent UUID-only success comparison.
- `client.session_pool_discard` has 4 independent public checks alongside `client.session_pool_unused`. Session test 2 makes no server calls. Creation sets lastUse in the driver specification. The C release starts with a never-used sentinel and prunes that entry. Its LIFO test updates internal last use before return. Check the literal schedule and compare it with actual use through a session-bound ping.
- `client.session_pool_gossip` has 1 independent public check alongside `client.session_pool_clock`. Session prose 3 requires a clock on the first command. The C test uses a single client whose initial selection seeds its clock from hello. A fresh pool takes a topology snapshot before the application handshake updates the topology and ignores monitor times. Keep the public first-ping requirement independent of the post-write heartbeat comparison in test 20.
- `client.session_support_release` has 2 independent public checks alongside `client.session_support_start`. Session test 19 and the driver specification require successful creation and local errors at first use. The C test and release check the topology timeout during creation. A private relay controls the timeout in hello replies only. No operation result is inferred when no handle is returned.
- `client.setter_mapping` has 10 independent public checks alongside `client.setter_find`. The older transformation derives both fields from signed inputs and omits explicit zeroes. The release setters store the two fields independently. These are predictions for a signed limit and an unsigned batch setter before the first next call. A negative batch is outside that public C interface.
- `client.signed_columns` has 1 independent public check alongside `client.pre_epoch`. Apply the independent signed component calculation to each original output. Compare the whole row set, including millisecond controls where present. Keep the calendar result as the primary obligation.
- `client.signed_shift` has 32 independent public checks alongside `client.parts_shift`. Carry both calendar and signed remainder readings through an ordered aggregate cursor. Both require the same command events and all projected component values.
- `client.single_deviation` has 1 independent public check alongside `client.removable_zero`. Check the typed removable window vector in a monitored C cursor, including a second batch. Keep the published double comparison as a separate full row check.
- `client.split_envelope` has 3 independent public checks alongside `client.split_type`. Check the same ErrorReply fields on the returned BSON. The C error domain and code mapping remain obligations even when a server omits an error field.
- `client.stats_action` has 2 independent public checks alongside `client.stats_stage`. The privilege catalog grants both read modes with queryStatsReadTransformed alone. The stage page also requires queryStatsRead. Keep both response predictions on the same two calls and check the other four grant sets independently.
- `client.sunday_syntax` has 8 independent public checks alongside `client.directives`. An unrecognized format must fail the command. A fallback returned as a cursor row fails this separate interpretation, as does a client-side error.
- `client.time_idl` has 18 independent public checks alongside `client.time_limit`. The 8.0 public test requires rejection above the int32 ceiling. Check whether a successful reply can instead be justified by the published nonnegative safeInt64 field shape.
- `client.truncate_decimal` has 10 independent public checks alongside `client.round_decimal`. Test the two decimal modes on a C cursor. Compare complete rows under each reading while holding the request, events and stored text fixed.
- `client.txn_local_preference_261` has 12 independent public checks alongside `client.txn_local_preference`. The transaction specification names a diagnostic. Retain the separate C transaction error beginning with capital R. Check the full message and no dispatch at the same read site.
- `client.txn_local_read_261` has 6 independent public checks alongside `client.txn_local_read`. The transaction specification names a diagnostic. In the C cursor and command paths the local error omits the article before transaction and ends without punctuation. Require this exact text and no event.
- `client.txn_local_unack_261` has 1 independent public check alongside `client.txn_local_unack`. The transaction specification names a diagnostic. Require the C release's singular acknowledgment diagnostic with its exact case. The start fails in invalid state without a command.
- `client.txn_local_write_261` has 4 independent public checks alongside `client.txn_local_write`. The transaction specification names a diagnostic. The C insert and write command helpers use a shorter diagnostic than the client bulk error. Check the shorter wording and empty event sequence on the original failure.
- `client.unack_delete_refusal` has 2 independent public checks alongside `client.unack_hint`. The DeleteManyModel hint text requires an error on unacknowledged OP_MSG without the older-server condition used on adjacent models. The driver tests from 4.4 onward instead expect dispatch. After successful queueing, check a local refusal at execution separately from the send and do not infer a deletion from the missing reply.
- `client.unknown_zone_first` has 11 independent public checks alongside `client.zone_precedence`. The generic zone grammar omits the one-letter alias. Test whether validating the timezone argument precedes every parsing and null fallback. This includes a fresh copy of the three-column projection.
- `client.validate_binary_flag` has 4 independent public checks alongside `client.diagnostic_pair`. The manual specifies boolean flags. Its aggregation conversion of binary data to true is a distinct testable analogy, without a promise that validate applies that conversion.
- `client.week_invalid` has 3 independent public checks alongside `client.week_layout`. Test a server syntax error on collection cursor iteration independently of the database command comparison. Require the original server error document, the C error and no returned rows.
- `client.z_alternative` has 42 independent public checks alongside `client.z_option`. The C command makes the same distinction between a successful UTC result and failure with server code 40485. Preserve the required monitored event on both readings.
- `cluster.single` has 4 independent public checks alongside `cluster.one_effect`. Only one parameter can be applied by this command. For a compound input outside the documented domain check rejection with no change or success with exactly one requested effect, in both input orders. Keep the stronger rejection and unchanged-catalog predictions as separate checks. No authority was found for a tie-break.
- `cluster.standalone` has 4 independent public checks alongside `cluster.local_set`. The release starts a standalone for cluster parameter testing and explicitly sets and reads change stream options. Check identity, update and reset both modeled names with joint readback. Preserve the broader exclusion on each attempt.
- `cluster_catalog.balance` has 9 independent public checks alongside `cluster_catalog.configured`. The release catalog test checks the configured size calculated from bytes or its default. Keep the manual's integer representation separate from the exact numeric MiB amount and all other balancing fields.
- `clustered.count` has 6 independent public checks alongside `clustered.physical`. The release signature test subtracts the clustered identifier from the catalog length before checking build counts. Check both physical build and logical catalog counts for creation, retry and removal.
- `convert.binary_identity` has 6 independent public checks alongside `convert.binary_relabel`. The 8.0 release tests show generic, UUID and user-defined target subtypes on identical bytes. Retain the manual 8.0 identity claim separately on every subtype change.
- `convert.double_edge` has 4 independent public checks alongside `convert.double_bounds`. The release tests exercise both nearest doubles outside the int32 boundaries, including fallback. Preserve the manual truncation-first prediction while testing decimal separately.
- `convert.listed_formats` has 2 independent public checks alongside `convert.auto`. The 8.0 manual lists five format names. The 8.0.38 release cases additionally give exact output for auto on subtype 0 and 4. Keep rejection under the exhaustive-list reading as a separate check.
- `convert.numeric_spelling` has 1 independent public check alongside `convert.nonfinite_text`. The release exercises signed, case-insensitive nonfinite spellings for numeric conversions. The manual requires base-ten numeric text. Keep the independent fallback prediction for both floating point targets.
- `convert.truncate_decimal` has 10 independent public checks alongside `convert.round_decimal`. Both 8.0.38 conversion examples discard only a low final digit. The release decimal tests distinguish rounding modes, but do not select a mode for this conversion. Keep toward-zero rounding as a separate prediction alongside nearest-even for both signs and three cuts.
- `convert.uuid_nonstring` has 1 independent public check alongside `convert.uuid_default`. Apply the explicitly specified conversion shorthand including its default onNull branch before ordinary type checking. Test the conflicting broad error sentence separately on null. Keep non-null non-string rejection.
- `cover.any_order` has 60 independent public checks alongside `cover.examine`. The all-fields reading predicts equivalent work for either index order. Preserve that initial prediction when the point predicate omits the first field. The prefix-based reading predicts a full fetch.
- `cover.independent` has 12 independent public checks alongside `cover.key`. The ordinary field projection omits a missing component. Retain this reading on the same matched row as the SERVER-23229 covered-key example.
- `cover.nonprefix` has 12 independent public checks alongside `cover.document`. The initial prediction treats an index containing both fields as sufficient to return a key even with no predicate on the prefix. Compare that prediction against the document result.
- `cursor.full_limit` has 12 independent public checks alongside `cursor.limit_exhaust`. The core manual treats exhaustion as closure and find has a hard limit. That does not specify detection at an exact boundary. The driver specification states the stronger live-id prediction explicitly. Compare both on identical final batches without assuming either id for a later request.
- `date.assignment_twice` has 3 independent public checks alongside `write.assignment_preserved`. A second successful pipeline advances the counter but computes the same instant. Check the full postcondition even if neither error prediction passed.
- `date.complete_short_year` has 3 independent public checks alongside `date.layout_error`. The incomplete year example does not settle the width of a complete date. Check the same alternative as the padded calendar control, retaining the original conversion failure.
- `date.input_year_equivalent` has 3 independent public checks alongside `date.input_year_controls`. The table prescribes four year digits. The release rejects 201 alone under %Y, which also omits the month and day. The release accepts unpadded fields for %G and %m. Extending this to %Y is a diagnostic inference only.
- `date.input_zone_equivalent` has 9 independent public checks alongside `date.input_zone_controls`. The manual bars a time zone with a Z suffix. The release rejection uses a nonzero regional offset. Treating a second UTC indication as equivalent to UTC alone is a separate inference. Each prediction includes both controls.
- `date.ordinal_public` has 1 independent public check alongside `date.ordinal_input`. The format table begins the input day of year at 001. The 8.0.38 date parser unit test explicitly reads 302 and renders day 303. The aggregation example likewise reads 5 as January 6. Require that displacement in the release profile and evaluate one-based input separately on the same dates.
- `date.redundant_utc` has 6 independent public checks alongside `date.double_zone`. The control covers a redundant UTC indication with a fallback. Transfer that reading to the complete expression without a fallback. Require the same UTC instant and test no nonzero or regional zone as equivalent.
- `date.signed_columns` has 6 independent public checks alongside `date.pre_epoch`. Apply the independent signed component calculation to each original output. Compare the whole row set, including millisecond controls where present. Keep the calendar result as the primary obligation.
- `date.signed_shift` has 32 independent public checks alongside `date.parts_shift`. The calendar field is nonnegative and the signed remainder follows the dividend. Compare a shifted second plus each component using the same result. The signed expression is a diagnostic inference. The documented date displacement retains the calendar portion.
- `date.sunday_syntax` has 8 independent public checks alongside `date.directives`. The manual lists %U and %w for input. The release treats an unknown directive as a syntax failure even with a conversion fallback. Test that alternative independently for the two Sunday fields. The release error example uses a different directive.
- `date.unknown_zone_first` has 11 independent public checks alongside `date.zone_precedence`. The generic zone grammar omits the one-letter alias. Test whether validating the timezone argument precedes every parsing and null fallback. This includes a fresh copy of the three-column projection.
- `date.week_invalid` has 3 independent public checks alongside `date.week_layout`. Use the existing unsupported directive interpretation on the complete calendar examples and on each missing-day example. The syntax check precedes conversion and cannot be hidden by onError.
- `declaration.common_read` has 7 independent public checks alongside `declaration.common_fields`. The non-strict common request object omits these fields or gives them an unrestricted BSON type. Check the ordinary ordered read independently of the typed generic rejection, without assuming any reply metadata.
- `declaration.find_legacy_strict` has 1 independent public check alongside `declaration.find_omission`. The find request specifies a custom document serializer that ignores null at $queryOptions. Use its command-specific behavior for the primary predicate. Check the generic object requirement and TypeMismatch independently on the same response.
- `declaration.find_manual` has 6 independent public checks alongside `declaration.find_omission`. The manual lists document options on find. A null value is outside that BSON type. Keep a separate TypeMismatch prediction alongside the command declaration's omission description.
- `dedicated.index_first` has 1 independent public check alongside `dedicated.index_path`. The release feature declaration excludes implicit shard creation at FCV 8.0. Its DDL test gates the true flag accordingly. Check false on the build and distinguish this from the end user's implicit namespace creation, retaining the original true interpretation on both parts of the reply.
- `dedicated.mapping` has 1 independent public check alongside `dedicated.addresses`. The field name restriction applies even if two roles have identical mappings. Retain the unique-name requirement and flag every duplicate. Validate the exact graph independently on all original name and value pairs, without converting repeated names to a dictionary.
- `dedicated.range_size` has 2 independent public checks alongside `placement.status`. The 8.0.38 reply declaration uses safeDouble for chunkSize. The numeric value in MiB must be exact. Check the manual's integer representation independently for every compliant, draining or imbalanced response.
- `defaults.omission` has 12 independent public checks alongside `defaults.effective`. The release checks the effective getter response separately from the persisted defaults. Require implicit local and majority values in these all-data voting sets. Preserve the omission prediction on the same getter replies.
- `diagnostic.host_scope` has 1 independent public check alongside `diagnostic.host_reply`. The published authorization matrix permits hostInfo on ordinary databases with the same cluster privilege. Check the complete success twice and preserve the manual database interpretation independently.
- `directed.returned_type` has 124 independent public checks alongside `directed.returned_value`. The public built-in tests check BSON tags and values independently on finite operands. Apply the tag assertion also to decimal and binary nonfinite inputs. It does not decide the value returned for decimal infinity.
- `distinct.independent` has 8 independent public checks alongside `distinct.indexed`. The release test records six index exceptions to the ordinary distinct result. Preserve its unindexed expectation on the very same reply to measure when index independence fails.
- `distribution.owners` has 34 independent public checks alongside `distribution.estimated`. The release test multiplies each member's storageStats average by its owned and orphaned counts. Validate the average against a separately derived exact physical byte total. Freeze this arithmetic relationship before I/O. Preserve the alternative direct-sum interpretation as an independent exact check.
- `drain.retained` has 1 independent public check alongside `drain.gone`. The manual keeps the donor draining whenever balancing is off. The 8.0.38 test explicitly stops the balancer, force-migrates the last jumbo chunk and waits for removal. Check the contrary membership prediction independently on the final listing before restarting balancing.
- `explain.output` has 6 independent public checks alongside `explain.writing`. The release explicitly supports both execution verbosity modes with a non-writing terminal stage. Inspect the plan and destination and check both namespaces after the explanation. Retain the documented prohibition on each execution request.
- `fulltext.aggregation_or` has 2 independent public checks alongside `fulltext.match_or`. The aggregation restriction links to the expression operator. A leading match contains a query predicate and accepts the indexed query operator documented for find. Exercise overlapping and disjoint unions, the unindexed rejection and an actual expression rejection. Preserve the blanket prohibition as an additional comparison.
- `gaps.carry_order` has 3 independent public checks alongside `gaps.incoming`. The release translates a carry-only fill directly to a window with no sort. Check the input order with and without an explicit preceding sort, and continue to require sortBy for linear fill.
- `gaps.empty_target` has 2 independent public checks alongside `gaps.no_instruction`. The strict declaration makes both instructions optional. Interpret an empty specification as contributing no assignment. Test the public rejection separately on empty-only and mixed output.
- `geo.exclude_box` has 1 independent public check alongside `geo.point_box`. The release geometry comparison test explicitly matches a stored GeoJSON Point with each legacy operand. Project only stored Points and preserve the distinct operand syntax and the original readings of the manual.
- `geo.exclude_center` has 1 independent public check alongside `geo.point_center`. The release geometry comparison test explicitly matches a stored GeoJSON Point with each legacy operand. Project only stored Points and preserve the distinct operand syntax and the original readings of the manual.
- `geo.exclude_polygon` has 1 independent public check alongside `geo.point_polygon`. The release geometry comparison test explicitly matches a stored GeoJSON Point with each legacy operand. Project only stored Points and preserve the distinct operand syntax and the original readings of the manual.
- `greeting.repeat_once` has 1 independent public check alongside `greeting.repeat_type`. The release rejects an incomplete client on an initialized socket as an attempted mutation. Test the same precedence for a string, independently of the document type check.
- `inspect.background` has 1 independent public check alongside `inspect.standalone`. The release validation hook permits CommandNotSupported for a background scan. Exclude all other errors for this ordinary quiescent collection, check a complete scan or the precise rejection and preserve the UUID and data either way. Continue to check unconditional success independently.
- `jumbo.size` has 3 independent public checks alongside `placement.status`. The 8.0.38 reply declaration uses safeDouble for chunkSize. The numeric value in MiB must be exact. Check the manual's integer representation independently for every compliant, draining or imbalanced response.
- `limits.positive_skip` has 2 independent public checks alongside `limits.zero_skip`. The 8.0.38 command test requires all twenty rows after a zero skip. Keep the positive count restriction in the manual as an independent rejection on the same command.
- `locks.report` has 4 independent public checks alongside `locks.queues`. The manual identifies a conversion target and shows NONE in one example. The held-lock test requires the mode and resource even without an active conversion. Validate the target whenever present and separately require the example fields in full.
- `locks.router` has 1 independent public check alongside `locks.parity`. The unsharded router parity test requires success on both endpoints and checks the response keys. Retain the manual restriction independently and verify both endpoint identities.
- `maint.same` has 1 independent public check alongside `maint.continuous`. The release workload accepts success or ObjectIsBusy for concurrent enables. It does not promise idempotence. Check both outcomes against the same subsequent reconfiguration barrier, then disable, change options and inspect the records. Retain unconditional rejection as the stronger manual reading.
- `manual.range_atomic` has 6 independent public checks alongside `manual.range_split`. Write concern describes acknowledgment. The release moveChunk test keeps the original owner after an impossible concern. The moveRange test interrupts a majority write and explicitly notes a write concern override. Neither establishes rollback for moveRange with an impossible voter count. Check the no-effect interpretation separately against the complete catalog and both members. Require an exact and consistent state and all routed data on either path.
- `manual.throttle` has 9 independent public checks alongside `manual.transfer`. The migration option tests discard the write concern when secondary throttling is off or absent. The command workload requires a command failure for an impossible enabled concern. Check both the command and the physical transfer. Keep the table's stronger rejection reading separate.
- `map.finalizer` has 1 independent public check alongside `map.null`. The manual lists functions as JavaScript or string. The release declaration explicitly permits null as a finalizer. Predict the result without finalization, and independently check rejection under the narrower type list.
- `merge.inert_accept` has 1 independent public check alongside `merge.inert`. The release test covers the combined actions explicitly, including error 51181 and an unchanged target. Retain independent action composition as a comparison only.
- `metadata.sparse` has 2 independent public checks alongside `metadata.index_effect`. Both the manual and the IDL exclude sparse from the stable contract. The release examples establish the strict hint restriction and metadata finding, without a positive authority for strict creation. Preserve the error and unchanged-catalog obligation as failing independent checks and verify the actual transition for consistency.
- `migration.throttle` has 1 independent public check alongside `migration.ignored`. The same-owner request carries a disabled throttle. The release migration parser explicitly ignores its concern. Check no change on a successful acknowledgment and retain the manual rejection predicate separately.
- `modulus.rejection` has 152 independent public checks alongside `modulus.zero`. The published zero divisor examples assert both rejection and specific codes. The JavaScript commands use int, long and double. Decimal coverage comes from slot-based scalar and block tests. Check a failed command independently of transferring that code pair to the other shapes.
- `numeric.precision` has 10 independent public checks alongside `numeric.endpoints`. The upper endpoint is a success case. The release rejects 101 and -21. Apply the inclusive interval to both operators, test both endpoints, and score the manual exclusive bounds separately.
- `object.missing_input` has 3 independent public checks alongside `object.absent_input`. The release asserts omission for nested absent inputs and preserves explicit null. Keep the manual null prediction for both nested and direct absence.
- `object.read_type` has 2 independent public checks alongside `object.scalar_input`. The scalar example omits the key for true. Exercise that example and its integer and string generalization while scoring the stated error separately. Preserve mutation errors.
- `oplog.persist` has 2 independent public checks alongside `oplog.reopen`. The manual's normal restart claim and the process guide's unclean termination warning address different conditions. Verify normal exit before testing persistence with each startup setting. Keep the stronger assertion on controlled interruption as a separate comparison before and after a flush.
- `option.hash_binary_scope` has 1 independent public check alongside `option.diagnostic_type`. The manual gives omission and empty arrays the same scope. Test that scope separately for an input outside the array type without relaxing the rejection rule.
- `option.limit_effect` has 1 independent public check alongside `option.write_state`. A successful delete of the sole matching identifier and a command rejection predict different intervening rows. Check both predictions and retain the same fixed final read.
- `option.limit_execution` has 2 independent public checks alongside `option.limit_binary`. The command requires integer zero or one. The IDL delegates the value to a custom reader and the published parser test rejects numeric examples. Keep the inferred binary rejection. Separately test the consequences if the operation executes. Both legal values have the same effect on a unique match. This comparison cannot establish a coercion rule.
- `option.merge_envelope` has 1 independent public check alongside `option.merge_type`. Separate the shared ErrorReply fields for a malformed bounds array from command rejection and retention of all three original cuts.
- `option.rotation_generic` has 1 independent public check alongside `option.rotation_comment`. The command page limits the rotation message to a string. The generic comment declaration accepts any BSON value. Retain strict rejection and the accompanying file preservation check. Score generic command success separately on the same binary input. Under explicit logging, also require the actual file and global buffer to carry the comment in the C profiles.
- `option.split_envelope` has 3 independent public checks alongside `option.split_type`. Compare the release ErrorReply fields independently of selector rejection. The C decoder explicitly describes command failures without a code.
- `option.time_idl` has 18 independent public checks alongside `option.time_wide`. The 8.0 public test requires rejection above the int32 ceiling. Check whether a successful reply can instead be justified by the published nonnegative safeInt64 field shape.
- `option.validate_binary_flag` has 4 independent public checks alongside `option.diagnostic_type`. The manual specifies boolean flags. Its aggregation conversion of binary data to true is a distinct testable analogy, without a promise that validate applies that conversion.
- `owner_index.cleanup` has 8 independent public checks alongside `owner_index.partial`. The manual prescribes removing the inconsistent index through mongos. It promises no aggregate status. Release tests show suppression of missing-index errors on routed drops, propagation when no shard succeeds, and mixed raw statuses for index operations. Require the owning copy to be removed, restrict any 27 to the known missing peer and check overall success separately. A second drop must now fail on both owners.
- `path.present_clear` has 10 independent public checks alongside `path.already_null`. The release unset example distinguishes an existing array member from an out-of-bounds path. Its unit test marks a clear as a non-noop. Count addressed writes as a separate inference. Neither example states the count at null.
- `phases.scope` has 3 independent public checks alongside `phases.noop`. The declaration confines coordinated phases to shards. Test rejection outside that scope separately from the hypothesis that repeating the existing version on an ordinary replica is a no-op after parsing. The published no-op test omits phase. No version transition is inferred.
- `placement.compliant` has 10 independent public checks alongside `placement.status`. The 8.0.38 reply declaration uses safeDouble for chunkSize. The numeric value in MiB must be exact. Check the manual's integer representation independently for every compliant, draining or imbalanced response.
- `placement.rollback` has 3 independent public checks alongside `placement.prerequisite`. The index is a prerequisite to sharding. Missing zones on a hashed key have a published rejection code but no rollback guarantee. Keep the unchanged-index hypothesis independently scored. Require either the exact old catalog or only the new supporting index and verify its subsequent persistence.
- `places.manual_leading` has 8 independent public checks alongside `places.round_leading`. The manual states both nearest rounding and a zero result when the magnitude of a negative place reaches the digit count. The manual example is below halfway. Test both interpretations above and below halfway and on the tie.
- `places.manual_width` has 2 independent public checks alongside `places.round_width`. The release widens positive overflow. Extending it to negative overflow is an inference. The manual says the returned type matches the input. The projected type alone cannot establish the correct rounded integer.
- `places.overflow_type` has 62 independent public checks alongside `places.overflow_value`. The manual preserves input type. The release example promotes positive int32 overflow. Score the type sentence on the actual projected value for both signs, keeping the exact nearest number and widening on the original comparison. Type evidence alone gives no credit for sign or magnitude.
- `profile.level` has 2 independent public checks alongside `profile.no_change`. The level list constrains state. The integer command argument also admits queries. No cited authority specifies a unique status for 3. Preserve the proposed error check independently while checking a complete prior state on success and a subsequent readback on both branches.
- `profile.note` has 7 independent public checks alongside `profile.note_change`. The release checks the note on the installation reply and subsequent readback. Keep previous-filter absence separate from note presence. Check query, null input, removal and the next clean reply.
- `qe.delete_unsupported` has 1 independent public check alongside `qe.delete_raw`. The supported operations table describes drivers using encryption. Check the stronger reading that an unsupported multi-delete also fails on the wire. Independently apply the release limit-zero declaration to unencrypted records and verify the count and both state collections. This does not assert support for encrypted multi-delete.
- `qe.optional_catalog` has 1 independent public check alongside `qe.missing_type`. The optional type interpretation predicts a catalog entry preserving the supplied path and key id, with no synthesized type or queries.
- `qe.optional_type` has 1 independent public check alongside `qe.missing_type`. The public creation grammar requires a named type. The release marks the type optional. Check the latter independently for a field without queries.
- `qe.payload_equality` has 10 independent public checks alongside `qe.type_equality`. Both equality test tables forbid five additional types beyond the manual configuration exclusions. Check independently whether the restriction also applies at creation. Preserve the primary schema prediction.
- `qe.payload_equality_absent` has 10 independent public checks alongside `qe.catalog`. Both equality test tables forbid five additional types beyond the manual configuration exclusions. Check independently whether the restriction also applies at creation. Require an empty catalog for the rejected owner.
- `qe.payload_unindexed` has 4 independent public checks alongside `qe.type_unindexed`. The automatic operation rules exclude four value types. The release permits JavaScript with scope when unindexed. Check independently whether the restriction also applies at creation. Preserve the primary schema prediction.
- `qe.payload_unindexed_absent` has 4 independent public checks alongside `qe.unindexed_list`. The automatic operation rules exclude four value types. The release permits JavaScript with scope when unindexed. Check independently whether the restriction also applies at creation. Require an empty catalog for the rejected owner.
- `qe.required_bounds` has 4 independent public checks alongside `qe.unbounded`. The manual requires bounds for decimal and double. The release and C fixtures include ranges with no bounds or precision. Retain both requirements on the same request.
- `quantile.window_null` has 2 independent public checks alongside `quantile.empty_window`. The general empty-window table prescribes scalar null for incompatible inputs and empty frames. The release window tests prescribe one null for each requested percentile. Score the general result independently on both types of frame.
- `read_limit.default` has 4 independent public checks alongside `read_limit.identity`. Access control is disabled in the unrestricted deployment. Require a complete result there, and use explicit identities in a private secure replica to demonstrate default expiration, privilege bypass and short or long explicit overrides. Retain the unrestricted expiration claim as a separate comparison.
- `read_limit.wait` has 7 independent public checks alongside `read_limit.unreached`. The selected timestamp has never been issued. The release rejects future times with InvalidOptions both in the snapshot example and in an independent outside-transaction time check. Apply the admission rule to the three snapshot read forms. Keep the deadline prediction separate from lack of admission.
- `replay.typed` has 3 independent public checks alongside `replay.reserved`. The declaration names transaction metadata on a shared applyOps structure. The release forbids replaying transactional entries administratively. Test whether the mere presence of each metadata key is rejected, and retain the independent reading that a false flag or the actual count has no effect.
- `reshape.collation` has 2 independent public checks alongside `reshape.catalog`. Both command and shell references require explicit simple collation. An optional IDL field does not remove that precondition. Retain rejection and the original index set as public predicates. Verify the default, reject explicitly non-simple input and check the catalog even after a contrary success.
- `rmode.details` has 2 independent public checks alongside `rmode.batch`. The insert and update manuals list the effective concern under errInfo. The shared release IDL makes the entire object optional. The CRUD specification treats it as opaque when present. Check the stronger manual reading at both router batch sites independently of delivery and of the combined code required for several errors.
- `role.missing_edge` has 2 independent public checks alongside `declaration.role_member`. The release test specifies success when the inherited role is absent. Test whether a complete pair of strings with one empty component can identify a missing role before applying the user command's nonempty-name restriction.
- `route.map` has 2 independent public checks alongside `route.addresses`. The field name restriction applies even if two roles have identical mappings. Retain the unique-name requirement and flag every duplicate. Validate the exact graph independently on all original name and value pairs, without converting repeated names to a dictionary.
- `sample.cutoff_equal` has 2 independent public checks alongside `sample.scan_plan`. The manual requires a scan when any of the listed conditions fails. A separate note describes sorting above five percent. Check the converse of that note at equality as a hypothesis only. Neither release example settles equality. Preserve the strict prediction.
- `sample.local_equal` has 1 independent public check alongside `sample.local_plan`. The manual requires a scan when any of the listed conditions fails. A separate note describes sorting above five percent. Check the converse of that note at equality as a hypothesis only. Neither release example settles equality. Preserve the strict prediction.
- `sample.view_inline` has 3 independent public checks alongside `sample.view_scan`. The sampling page says every view scans. The view page permits optimizing the combined pipeline. The release tests show that an empty definition and an empty filter both preserve all rows. Compare the two plans only for those definitions. Keep the selective filter as a separate scan control.
- `sample.zero` has 1 independent public check alongside `sample.empty`. The published JavaScript and unit tests require a successful empty draw at zero. Score the manual lower bound separately.
- `sampler.ignored` has 1 independent public check alongside `sampler.off_rate`. The release suite requires InvalidOptions for a rate with off. Verify that the rate remains unchanged and that a subsequent rate-free disable succeeds. Keep the command table's ignored-field interpretation separate.
- `sampler.ns_example` has 1 independent public check alongside `sampler.spelling`. The non-strict listing declaration defines only namespace. The original empty listing cannot establish alias support. Distinguish ns from namespace by filtering a known sample from a different collection.
- `script.scalar_init` has 2 independent public checks alongside `script.scalar_weight`. The published example and release test evaluate a field of the document key for initialization. A scalar key has no named field. Test the weight in both input orders and distinguish a renamed field from the original name. Keep the original extrapolation as an additional comparison.
- `selection.empty` has 2 independent public checks alongside `selection.absent`. Both expressions omit the result key for an empty array in the release tests. Keep the manual null case distinct and retain null for null or missing operands.
- `session.named_survival` has 4 independent public checks alongside `session.context_data`. The manual describes users and roles as owner selectors. The release IDL identifies these fields as impersonation data. With no lsid or uid the release matcher has no session restriction. Retain the owner interpretation for the two unrelated anonymous cursors, alongside explicit identifier controls and the existing two authenticated users.
- `session.pattern` has 3 independent public checks alongside `session.missing_uid`. The pattern IDL references the full two-field identity. The release example supplies the anonymous owner digest. Test both the rejected UUID-only request with intact cursors and the full selective kill with one surviving cursor. Retain the contrary success and cursor predictions.
- `session.refresh_missing` has 4 independent public checks alongside `session.refresh_visible`. The manual describes a refresh for an unmatched UUID as having no effect. The release workload refreshes previously unseen identifiers and counts them after synchronization. Check the all-unknown case in the cache and store. Keep a mixed set separate because one session matches.
- `shared.creation` has 1 independent public check alongside `shared.direct`. The shard fixture disallows implicit creation by default in the sharded procedure. The direct-connection test inserts into a missing collection. Check the stronger interpretation of the disabled metadata flag independently of the unversioned connection's direct insert and its surviving document.
- `shared.lag_positive` has 12 independent public checks alongside `shared.seconds`. The server-selection document requires code 160 below 90. The release parser tests accept zero and require rejection of minus one without an exact code. Check both positions independently of the connection-string sentinel.
- `shared.lag_width` has 2 independent public checks alongside `shared.lag_value`. The prose test limits the wire field to int32 or int64. Score its rejection against the 8.0 declaration accepting numeric values representable as int64. Both predictions see the same find response.
- `shared.position_present` has 2 independent public checks alongside `shared.commit_position`. The release explicitly declares the position optional. Two published tests remove it before comparing other fields and describe it as shard-only. Neither asserts presence on every shard. Check that stronger interpretation independently from the metadata and command results.
- `shared.primary_without_tags` has 2 independent public checks alongside `shared.primary_wildcard`. The public server test accepts a wildcard as an exception. The driver wire grammar forbids all primary tags. Read the same reply under each interpretation.
- `shared.strict_audit` has 1 independent public check alongside `shared.scalar`. The common entry-point arguments declare the audit value as IDLAnyType. The generic argument list declares an object. Check the strict object prediction separately from the read using a scalar, and require rejection of malformed fields inside an actual object.
- `shared.tags_array` has 12 independent public checks alongside `shared.tags_document`. The wire grammar requires documents throughout the array. The server IDL does not declare an element type. Compare the permissive reading in the presence of one wildcard on a topology with an eligible primary.
- `shared.tags_no_filter` has 8 independent public checks alongside `shared.tags_nonempty`. The wire shape requires a nonempty array or absence. The candidate algorithm treats an empty list as no constraint and the release IDL does not set a minimum length.
- `snapshot.public_history` has 2 independent public checks alongside `snapshot.conflicting_ddl`. The published routed snapshot test excludes untracked collections when index DDL intervenes. The default release disables tracking on creation. Check the unconditional read of the original rows independently and require the positive case both before DDL and on tracked collections.
- `split.unchanged` has 1 independent public check alongside `split.copied`. The 8.0 manual describes a successful no-op when chaining is disabled. The partitioned release test forces the remaining path and requires catch-up. Score one read against both complete prefixes before restoring the direct path.
- `statslive.timestamp` has 12 independent public checks alongside `statslive.clock`. The examples print Timestamp for asOf. The release tests require nonzero getTime readings. Check both positive BSON time types for this field and record the stricter example independently.
- `text.legacy_start` has 1 independent public check alongside `text.invalid_start`. Apply the documented alias before the byte operator's start rule. Score the deprecated empty-string example independently.
- `text.negative_example` has 1 independent public check alongside `text.negative_error`. Both negative start and negative end are rejected with 40097 by the release tests. Preserve the conflicting example value of minus one separately.
- `text.replace_octets` has 1 independent public check alongside `text.replace_unicode`. The release examples count empty boundaries on ASCII only. The manual describes an exact match in code points. Preserve the extension to every UTF-8 byte boundary as an independent prediction for the numeric projection.
- `text.replace_pattern` has 2 independent public checks alongside `text.string_find`. The release identifies non-string find as error 51745. Keep the manual whole-word result for both literal and dynamically selected regex values.
- `text.search_positions` has 3 independent public checks alongside `text.search_empty`. The release checks a slice equivalence and excludes nonempty matches starting at the upper bound. Compare starts on code points with the closed interval extension on identical empty-needle searches. Neither example directly specifies the final position on a nonempty string.
- `text.split_null` has 2 independent public checks alongside `text.split_nullable`. The 8.0.38 tests distinguish null or absent operands from actual non-string values. Keep both explicit null error predictions separately.
- `text.substring_type` has 4 independent public checks alongside `text.substring_coercion`. The byte tests explicitly coerce integers. The paired unit tests coerce the same date on both operators. Apply the same integral string rendering on the code point path as a testable inference and retain the manual rejection for both.
- `text.trim_characters` has 6 independent public checks alongside `text.trim_unit`. Use the unit named by the published diagnostic and the release error code for all three operators. Score the character-count reading on isolating multibyte inputs.
- `txn.catalog_automatic` has 8 independent public checks alongside `txn.catalog_attribution`. For an uncommitted namespace the public field description assigns creation to the index statement, so false remains the required statement-level attribution if present. Check that assertion independently of the IDL boolean, index counts and the durable catalog on commit or abort. A disagreement remains a reported public failure.
- `txn.catalog_recreate` has 4 independent public checks alongside `txn.catalog_exists`. The 8.0.38 transaction suite explicitly requires NamespaceExists followed by NoSuchTransaction on abort. Preserve the public no-op interpretation as a separate check. Verify rollback and terminal status for both completion requests.
- `update.replace_image` has 4 independent public checks alongside `update.replace_input`. The manual describes unchanged documents. The release examples cover identical replacement input and identifier preservation separately. They leave the comparison point unspecified when the input omits the identifier or moves it to the end.
- `upstream.primary_echo` has 1 independent public check alongside `upstream.primary`. The primary rejection in the topology test retains syncFromRequested in its local BSON builder. The OP_MSG error test checks a status plus independently supplied extra information. Test the stronger requirement that the primary returns the coordinator field to the client separately from the required error and the value of any echo.
- `view.natural` has 1 independent public check alongside `view.natural_rows`. The release find tests require natural sort and hint to succeed on a view. Retain the contrary restriction as an independent predicate against the sort result.
- `view.single_accept` has 1 independent public check alongside `view.closed`. The view note guarantees a closed cursor. Release findOne examples include limit one. Check that explicit form strictly and check optional-limit acceptance separately from the absence of an open cursor.
- `window.covariance_single` has 1 independent public check alongside `window.covariancepop`. The window tests and worked example require numeric zero for a single population pair and null for the sample. Retain the shared note's null prediction for the population as a separate check.
- `window.promoted_size` has 13 independent public checks alongside `window.removable_size`. The removable sum test checks the width after adding and removing each input. Score the public promotion rule independently for small long values and the signed lower boundary.
- `window.single_deviation` has 2 independent public checks alongside `window.removable_zero`. The removable accumulator asserts int32 zeros in its typed test vectors while the classic test uses a double. Keep the double comparison and isolate both plans with runtime controls and explain.
No separate review predicates are registered.

### Wire rules

| Rule | balanced-routers | certificate-users | columnstore-enabled | compress-disabled | compress-snappy | compress-snappy-zlib | compress-snappy-zstd | compress-zlib | compress-zstd | compress-zstd-zlib | compute | configured | depth-hundred | depth-minimum | historical-series | key-vault-replica | key-vault-write-concern | log-rename | log-reopen | no-scripting | oidc-local-peer | ping-both | ping-snappy | preset-router | private-shutdown | queryable-encryption | rank-fusion | replica | replicated-record-ids | router | sampled-queries | sampling | search-peer | secure | secure-replica | secure-router | session-store | shard-candidate | standalone | tls-files | two-routers | two-shard-routers | two-shards | voters |
|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|
| `wire.balance_probe` | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 1 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 1 | 0 | 0 | 0 | 0 | 0 |
| `wire.batch_size` | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 2 | 0 | 0 | 0 | 0 | 0 |
| `wire.binary_layout` | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 95 | 0 | 0 | 0 | 0 | 0 |
| `wire.body` | 107 | 158 | 12 | 112 | 112 | 112 | 112 | 112 | 112 | 112 | 36 | 30 | 38 | 12 | 0 | 4 | 4 | 96 | 97 | 19 | 0 | 0 | 0 | 50 | 22 | 4 | 183 | 9446 | 27 | 6531 | 96 | 35 | 208 | 99 | 10 | 10 | 122 | 160 | 38116 | 39 | 90 | 105 | 12179 | 1198 |
| `wire.bson` | 0 | 0 | 0 | 48 | 48 | 48 | 48 | 48 | 48 | 48 | 0 | 3 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 14 | 0 | 0 | 0 | 8 | 2 | 0 | 74 | 2016 | 0 | 626 | 0 | 4 | 22 | 0 | 0 | 0 | 4 | 0 | 14878 | 0 | 22 | 29 | 1763 | 7 |
| `wire.bson_native` | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 100 | 0 | 0 | 0 | 0 | 0 |
| `wire.checksum` | 0 | 0 | 0 | 16 | 16 | 16 | 16 | 16 | 16 | 16 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 5 | 0 | 5 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 46 | 0 | 0 | 0 | 0 | 0 |
| `wire.decimal` | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 8 | 0 | 0 | 0 | 0 | 0 |
| `wire.envelope` | 0 | 0 | 0 | 0 | 66 | 84 | 84 | 66 | 66 | 84 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 18 | 0 | 0 | 0 | 0 | 150 | 0 | 0 | 0 | 0 | 0 |
| `wire.exhaust` | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 13 | 0 | 13 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 28 | 0 | 0 | 0 | 0 | 0 |
| `wire.frame` | 107 | 158 | 12 | 112 | 112 | 112 | 112 | 112 | 112 | 112 | 36 | 30 | 38 | 12 | 0 | 4 | 4 | 96 | 97 | 19 | 0 | 0 | 0 | 50 | 16 | 4 | 183 | 9446 | 27 | 6531 | 96 | 35 | 208 | 99 | 10 | 10 | 122 | 160 | 38116 | 39 | 90 | 105 | 12161 | 1198 |
| `wire.intersection` | 0 | 0 | 0 | 16 | 16 | 16 | 16 | 16 | 16 | 16 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 |
| `wire.legacy_role` | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 6 | 0 | 0 | 0 | 0 | 0 |
| `wire.legacy_tags` | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 108 | 0 | 0 | 0 | 0 | 0 |
| `wire.negotiate` | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 24 | 0 | 0 | 0 | 0 | 43 | 0 | 0 | 0 | 0 | 0 |
| `wire.optional` | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 1 | 0 | 0 | 0 | 0 | 0 |
| `wire.query_hello` | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 6 | 0 | 0 | 0 | 0 | 0 |
| `wire.query_reply` | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 6 | 0 | 0 | 0 | 0 | 0 |
| `wire.regex` | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 148 | 0 | 0 | 0 | 0 | 0 |
| `wire.renegotiate` | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 24 | 0 | 0 | 0 | 0 | 24 | 0 | 0 | 0 | 0 | 0 |
| `wire.reply_codec` | 0 | 0 | 0 | 0 | 66 | 84 | 84 | 66 | 66 | 84 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 36 | 0 | 0 | 0 | 0 | 156 | 0 | 0 | 0 | 0 | 0 |
| `wire.secure_init` | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 2 | 2 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 |
| `wire.sequence` | 0 | 0 | 0 | 32 | 32 | 32 | 32 | 32 | 32 | 32 | 0 | 0 | 8 | 4 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 9 | 30 | 0 | 2 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 1535 | 0 | 0 | 0 | 41 | 0 |
| `wire.silence` | 0 | 0 | 0 | 16 | 16 | 16 | 16 | 16 | 16 | 16 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 24 | 0 | 0 | 0 | 0 | 0 |
| `wire.stream_codec` | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 15 | 0 | 0 | 0 | 0 | 0 |
| `wire.tls` | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 23 | 2 | 2 | 0 | 0 | 0 | 28 | 0 | 0 | 0 | 0 |
| `wire.tls_codec` | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 24 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 |

## Command obligations

The profile columns count raw requests. **OK** and **Error** count required command outcomes. A successful command can include individual write errors. Silent writes, interrupted commits, clean exits and variable outcomes appear only in the profile counts. **C events** counts required command-started events separately.

**Options** counts supplied paths over candidate request options in recognized tables. A dash means no such rows were extracted. See `coverage --command NAME` for source positions and open paths. The categories come from the manual index.

The release write concern table marks 107 commands as unsupported. 104 have a raw rejection requiring InvalidOptions without writeConcernError. Of 43 ordinary entries with a test definition, 43 require a successful raw response without writeConcernError for an explicit concern. 8 commands have other skip reasons. These counts concern individual requests. Output modes and deployment requirements still apply. The separate time-series table refers to another command in 1 case.

The named write concern tables define 8 replica cases and 18 router cases. 26 have both a majority and an undefined mode with subsequent observations. See `writeConcern.modes` for source lines and paired steps. These are modeled operations with private data, ranges and output keys. The original JavaScript programs are not executed.

The default read and write concern test selects 34 commands, 4 with a read check and 31 with a write check. It uses the profiler for 13 commands and the global log for 21. Across seven scenarios, 455/455 command, deployment and scenario combinations have an operation paired with its observation. All applicable combinations are modeled for 34 commands. See `concernDefaults` in each command record. A skip in this defaults table makes no claim about accepting an explicit concern.

First argument checks cover 158 of 158 current commands. The sources are 92 table rows, 38 templates, 3 alternate sources and 25 additional arguments from pages whose tables describe other fields. There are 70,087 requests with the documented form across all wire spellings and 8 deliberately malformed arguments. Direct success is required for 154 commands.

Requests supply 92 of 92 argument rows and 461 of 461 option rows. 553 rows have type checks. 44 pages have no recognized field table. A supplied option may have only rejection cases.

Of 460 distinct command and option paths, 455 require a successful command envelope and 384 have an explicit type rejection. Same-history [option pairs](README.md#option-pairs) cover 384 paths. Of those, 382 change the type and 113 change a value within the documented form. Both comparisons occur for 111 paths. A pair is a request contrast. The cause of a failure needs independent evidence.

56 of 56 unrestricted fields supply at least two BSON types on expected success or clean exit. These are separate from type rejections.

3 shutdown options use a clean exit as the positive outcome. 2 have a paired type rejection. No process exit counts as a successful command envelope.

Separately, 16 nested Search paths require exact forwarding to the private scripted peer and propagation of its supplied error. These receive no local type rejection or hosted-service validation credit.

The `analyzeShardKey` shell helper describes `shardKey`, `keyCharacteristics`, `readWriteDistribution`, `sampleRate`, `sampleSize`. The model schedules 10 shell calls. These parameters remain separate from raw command option coverage.

### Inputs outside field tables

Of the pages without a field table, 38 have a reviewed manual request template and 3 lack one. The remaining 3 were removed. Separate syntax checks cover 104 of 104 selected paths. Missing inputs account for 0 paths. Unresolved source readings account for 0. Among these paths, 43 also have a designated type rejection. These rejections receive no positive occurrence credit. The counts include each command argument. Nested fields count separately. A matching input establishes its form only.

Release declarations, tests and the authentication specification supply 5 of 5 additional positive input forms for the 3 active pages without manual templates. 2 forms have separate type rejections. These forms are counted separately. See `coverage --command NAME` for source locations.

- `applyOps` has an alternate source for `applyOps` (document array).
- `authenticate` has an alternate source for `authenticate` (integer one), `mechanism` (X.509 mechanism), `user` (string).
- `whatsmyuri` has an alternate source for `whatsmyuri` (integer one).

### Administration Commands

| Command | Status | balanced-routers | certificate-users | columnstore-enabled | compress-disabled | compress-snappy | compress-snappy-zlib | compress-snappy-zstd | compress-zlib | compress-zstd | compress-zstd-zlib | compute | configured | depth-hundred | depth-minimum | historical-series | key-vault-replica | key-vault-write-concern | log-rename | log-reopen | no-scripting | oidc-local-peer | ping-both | ping-snappy | preset-router | private-shutdown | queryable-encryption | rank-fusion | replica | replicated-record-ids | router | sampled-queries | sampling | search-peer | secure | secure-replica | secure-router | session-store | shard-candidate | standalone | tls-files | two-routers | two-shard-routers | two-shards | voters | OK | Error | C events | Options |
|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|
| `autoCompact` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 1 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 25 | 0 | 0 | 0 | 0 | 0 | 16 | 9 | 16 | 2/2 |
| `cloneCollectionAsCapped` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 7 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 19 | 0 | 0 | 0 | 0 | 0 | 13 | 13 | 15 | 4/4 |
| `collMod` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 24 | 5 | 13 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 181 | 0 | 0 | 0 | 0 | 1 | 148 | 76 | 197 | — |
| `compact` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 3 | 0 | 2 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 18 | 0 | 0 | 0 | 0 | 0 | 11 | 12 | 16 | 4/4 |
| `compactStructuredEncryptionData` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 23 | 0 | 0 | 0 | 0 | 0 | 1 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 12 | 12 | 14 | 1/1 |
| `convertToCapped` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 7 | 0 | 10 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 21 | 0 | 0 | 0 | 0 | 0 | 22 | 16 | 17 | 3/3 |
| `create` | partial | 0 | 0 | 1 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 1 | 0 | 0 | 0 | 655 | 4 | 256 | 0 | 4 | 16 | 0 | 0 | 0 | 0 | 0 | 656 | 0 | 0 | 4 | 43 | 7 | 1344 | 303 | 1941 | 22/22 |
| `createIndexes` | partial | 0 | 0 | 3 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 1 | 0 | 0 | 0 | 249 | 0 | 117 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 693 | 0 | 0 | 4 | 131 | 13 | 1096 | 114 | 905 | 24/24 |
| `currentOp` | partial, [deprecated 6.2](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/currentOp.txt#L21) | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 55 | 0 | 0 | 0 | 14 | 0 | 63 | 6 | 32 | 4/4 |
| `drop` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 26 | 0 | 16 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 35 | 0 | 0 | 0 | 16 | 0 | 81 | 12 | 147 | 2/2 |
| `dropConnections` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 3 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 10 | 0 | 0 | 0 | 0 | 0 | 5 | 8 | 7 | 2/2 |
| `dropDatabase` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 6 | 0 | 0 | 0 | 0 | 0 | 1 | 0 | 0 | 0 | 0 | 7 | 0 | 0 | 0 | 0 | 0 | 12 | 2 | 10 | 2/2 |
| `dropIndexes` | partial | 0 | 0 | 1 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 11 | 0 | 38 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 58 | 0 | 0 | 0 | 31 | 0 | 79 | 48 | 67 | 3/3 |
| `filemd5` | partial, [deprecated](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/filemd5.txt#L18) | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 2 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 52 | 0 | 0 | 0 | 0 | 0 | 44 | 10 | 18 | — |
| `fsync` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 10 | 0 | 13 | 0 | 0 | 0 | 0 | 0 | 0 | 1 | 0 | 51 | 0 | 0 | 0 | 117 | 3 | 183 | 12 | 20 | 3/3 |
| `fsyncUnlock` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 8 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 23 | 0 | 0 | 0 | 4 | 1 | 33 | 3 | 10 | — |
| `getAuditConfig` | rejection only, [deprecated 7.1](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/includes/deprecated-get-set-auditconfig.rst#L1) | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 3 | 0 | 0 | 0 | 0 | 0 | 0 | 3 | 1 | — |
| `getClusterParameter` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 54 | 0 | 1 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 4 | 0 | 0 | 0 | 2 | 0 | 55 | 6 | 20 | — |
| `getDefaultRWConcern` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 99 | 0 | 36 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 37 | 1 | 0 | 20 | 0 | 7 | 76 | 271 | 5 | 37 | 2/2 |
| `getParameter` | partial | 1 | 0 | 1 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 20 | 8 | 4 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 1 | 0 | 0 | 37 | 30 | 2 | 28 | 16 | 0 | 0 | 0 | 0 | 0 | 0 | 1 | 137 | 0 | 1 | 1 | 68 | 38 | 385 | 9 | 62 | 2/2 |
| `killCursors` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 90 | 0 | 4 | 1 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 134 | 0 | 0 | 4 | 21 | 1 | 252 | 3 | 245 | 2/2 |
| `killOp` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 13 | 0 | 0 | 0 | 0 | 0 | 5 | 8 | 2 | 2/2 |
| `listCollections` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 6 | 0 | 0 | 0 | 1332 | 9 | 167 | 0 | 2 | 32 | 0 | 0 | 0 | 0 | 0 | 1081 | 0 | 0 | 0 | 339 | 7 | 2964 | 11 | 1807 | 4/4 |
| `listDatabases` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 5 | 0 | 8 | 0 | 0 | 0 | 3 | 3 | 3 | 0 | 0 | 32 | 0 | 0 | 0 | 1 | 0 | 45 | 10 | 131 | 4/4 |
| `listIndexes` | partial | 0 | 0 | 6 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 5 | 0 | 0 | 0 | 104 | 0 | 179 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 807 | 0 | 0 | 0 | 581 | 21 | 1687 | 16 | 900 | 2/2 |
| `logRotate` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 22 | 19 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 36 | 5 | 21 | 1/1 |
| `reIndex` | partial, [deprecated 6.0](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/reIndex.txt#L21) | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 1 | 0 | 1 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 8 | 0 | 0 | 0 | 0 | 0 | 3 | 7 | 8 | — |
| `removeQuerySettings` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 45 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 1 | 0 | 0 | 0 | 0 | 0 | 43 | 3 | 34 | — |
| `renameCollection` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 28 | 0 | 6 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 36 | 0 | 0 | 0 | 2 | 0 | 38 | 34 | 35 | 4/4 |
| `rotateCertificates` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 11 | 0 | 0 | 0 | 0 | 6 | 5 | 2 | 1/1 |
| `setAuditConfig` | rejection only, [deprecated 7.1](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/includes/deprecated-get-set-auditconfig.rst#L1) | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 2 | 0 | 0 | 0 | 0 | 0 | 0 | 2 | 1 | 2/2 |
| `setClusterParameter` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 51 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 4 | 0 | 0 | 0 | 0 | 0 | 48 | 5 | 24 | — |
| `setDefaultRWConcern` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 73 | 0 | 41 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 19 | 1 | 0 | 2 | 0 | 2 | 31 | 135 | 34 | 24 | 4/4 |
| `setFeatureCompatibilityVersion` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 15 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 9 | 0 | 0 | 0 | 3 | 0 | 13 | 14 | 5 | — |
| `setIndexCommitQuorum` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 7 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 19 | 6 | 20 | 1 | 3/3 |
| `setParameter` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 6 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 44 | 0 | 88 | 6 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 63 | 0 | 0 | 0 | 20 | 4 | 220 | 11 | 5 | — |
| `setQuerySettings` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 60 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 1 | 0 | 0 | 0 | 0 | 0 | 44 | 17 | 47 | 7/7 |
| `setUserWriteBlockMode` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 33 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 20 | 13 | 23 | 2/2 |
| `shutdown` | no required success | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 11 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 5 | 1 | 3/3 |

### Aggregation Commands

| Command | Status | balanced-routers | certificate-users | columnstore-enabled | compress-disabled | compress-snappy | compress-snappy-zlib | compress-snappy-zstd | compress-zlib | compress-zstd | compress-zstd-zlib | compute | configured | depth-hundred | depth-minimum | historical-series | key-vault-replica | key-vault-write-concern | log-rename | log-reopen | no-scripting | oidc-local-peer | ping-both | ping-snappy | preset-router | private-shutdown | queryable-encryption | rank-fusion | replica | replicated-record-ids | router | sampled-queries | sampling | search-peer | secure | secure-replica | secure-router | session-store | shard-candidate | standalone | tls-files | two-routers | two-shard-routers | two-shards | voters | OK | Error | C events | Options |
|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|
| `aggregate` | partial | 24 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 29 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 2 | 0 | 0 | 0 | 6 | 0 | 0 | 72 | 407 | 0 | 363 | 27 | 13 | 51 | 0 | 0 | 0 | 62 | 0 | 7768 | 0 | 0 | 4 | 384 | 41 | 6655 | 2598 | 7507 | 12/12 |
| `count` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 24 | 0 | 135 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 380 | 0 | 0 | 0 | 43 | 14 | 499 | 97 | 243 | 8/8 |
| `distinct` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 27 | 0 | 50 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 330 | 0 | 0 | 0 | 15 | 14 | 389 | 47 | 340 | 7/7 |
| `mapReduce` | partial, [deprecated 5.0](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/includes/fact-use-aggregation-not-map-reduce.rst#L1) | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 2 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 2 | 0 | 12 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 83 | 0 | 0 | 0 | 16 | 0 | 46 | 69 | 73 | 15/15 |

### Atlas Search

| Command | Status | balanced-routers | certificate-users | columnstore-enabled | compress-disabled | compress-snappy | compress-snappy-zlib | compress-snappy-zstd | compress-zlib | compress-zstd | compress-zstd-zlib | compute | configured | depth-hundred | depth-minimum | historical-series | key-vault-replica | key-vault-write-concern | log-rename | log-reopen | no-scripting | oidc-local-peer | ping-both | ping-snappy | preset-router | private-shutdown | queryable-encryption | rank-fusion | replica | replicated-record-ids | router | sampled-queries | sampling | search-peer | secure | secure-replica | secure-router | session-store | shard-candidate | standalone | tls-files | two-routers | two-shard-routers | two-shards | voters | OK | Error | C events | Options |
|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|
| `createSearchIndexes` | partial, [Atlas only](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/includes/atlas-search-commands/atlas-only-db-command.rst#L3) | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 7 | 0 | 0 | 0 | 0 | 28 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 12 | 23 | 24 | 12/12 |
| `dropSearchIndex` | partial, [Atlas only](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/includes/atlas-search-commands/atlas-only-db-command.rst#L3) | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 4 | 0 | 0 | 0 | 0 | 13 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 5 | 12 | 10 | 2/2 |
| `updateSearchIndex` | partial, [Atlas only](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/includes/atlas-search-commands/atlas-only-db-command.rst#L3) | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 6 | 0 | 0 | 0 | 0 | 38 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 9 | 35 | 32 | 11/11 |

### Auditing Commands

| Command | Status | balanced-routers | certificate-users | columnstore-enabled | compress-disabled | compress-snappy | compress-snappy-zlib | compress-snappy-zstd | compress-zlib | compress-zstd | compress-zstd-zlib | compute | configured | depth-hundred | depth-minimum | historical-series | key-vault-replica | key-vault-write-concern | log-rename | log-reopen | no-scripting | oidc-local-peer | ping-both | ping-snappy | preset-router | private-shutdown | queryable-encryption | rank-fusion | replica | replicated-record-ids | router | sampled-queries | sampling | search-peer | secure | secure-replica | secure-router | session-store | shard-candidate | standalone | tls-files | two-routers | two-shard-routers | two-shards | voters | OK | Error | C events | Options |
|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|
| `logApplicationMessage` | rejection only | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 1 | 0 | 0 | 0 | 0 | 1 | 0 | 0 | 0 | 0 | 0 | 0 | 2 | 2 | — |

### Authentication Commands

| Command | Status | balanced-routers | certificate-users | columnstore-enabled | compress-disabled | compress-snappy | compress-snappy-zlib | compress-snappy-zstd | compress-zlib | compress-zstd | compress-zstd-zlib | compute | configured | depth-hundred | depth-minimum | historical-series | key-vault-replica | key-vault-write-concern | log-rename | log-reopen | no-scripting | oidc-local-peer | ping-both | ping-snappy | preset-router | private-shutdown | queryable-encryption | rank-fusion | replica | replicated-record-ids | router | sampled-queries | sampling | search-peer | secure | secure-replica | secure-router | session-store | shard-candidate | standalone | tls-files | two-routers | two-shard-routers | two-shards | voters | OK | Error | C events | Options |
|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|
| `authenticate` | partial | 0 | 17 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 13 | 4 | 4 | — |
| `logout` | partial, [deprecated 5.0](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/logout.txt#L21) | 0 | 13 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 4 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 15 | 2 | 4 | — |

### Diagnostic Commands

| Command | Status | balanced-routers | certificate-users | columnstore-enabled | compress-disabled | compress-snappy | compress-snappy-zlib | compress-snappy-zstd | compress-zlib | compress-zstd | compress-zstd-zlib | compute | configured | depth-hundred | depth-minimum | historical-series | key-vault-replica | key-vault-write-concern | log-rename | log-reopen | no-scripting | oidc-local-peer | ping-both | ping-snappy | preset-router | private-shutdown | queryable-encryption | rank-fusion | replica | replicated-record-ids | router | sampled-queries | sampling | search-peer | secure | secure-replica | secure-router | session-store | shard-candidate | standalone | tls-files | two-routers | two-shard-routers | two-shards | voters | OK | Error | C events | Options |
|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|
| `buildInfo` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 5 | 0 | 0 | 0 | 2 | 0 | 5 | 2 | 2 | — |
| `collStats` | partial, [deprecated 6.2](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/collStats.txt#L22) | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 36 | 0 | 3 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 109 | 0 | 0 | 0 | 0 | 0 | 125 | 23 | 52 | 1/1 |
| `connPoolStats` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 4 | 0 | 0 | 0 | 0 | 0 | 2 | 2 | 1 | — |
| `connectionStatus` | partial | 0 | 53 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 4 | 0 | 0 | 0 | 0 | 0 | 5 | 1 | 1 | 0 | 0 | 14 | 0 | 0 | 0 | 0 | 0 | 75 | 3 | 354 | 1/1 |
| `dataSize` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 3 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 56 | 0 | 0 | 0 | 0 | 0 | 37 | 22 | 24 | 4/4 |
| `dbHash` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 30 | 0 | 0 | 0 | 0 | 0 | 22 | 8 | 25 | 2/2 |
| `dbStats` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 12 | 0 | 0 | 0 | 0 | 0 | 8 | 4 | 4 | 2/2 |
| `explain` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 16 | 0 | 18 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 702 | 0 | 0 | 0 | 6 | 0 | 694 | 48 | 203 | 2/2 |
| `getCmdLineOpts` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 4 | 0 | 0 | 0 | 0 | 0 | 2 | 2 | 1 | — |
| `getLog` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 14 | 15 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 147 | 0 | 140 | 6 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 11 | 0 | 0 | 0 | 0 | 0 | 330 | 3 | 28 | — |
| `hostInfo` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 6 | 0 | 0 | 0 | 0 | 0 | 4 | 2 | 1 | — |
| `listCommands` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 3 | 0 | 3 | 0 | 0 | 0 | 2 | 2 | 2 | 0 | 0 | 9 | 0 | 0 | 0 | 0 | 0 | 19 | 2 | 19 | — |
| `lockInfo` | partial, [internal](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/lockInfo.txt#L22) | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 1 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 10 | 0 | 0 | 0 | 0 | 0 | 8 | 3 | 1 | — |
| `ping` | partial | 0 | 0 | 0 | 16 | 16 | 16 | 16 | 16 | 16 | 16 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 18 | 18 | 0 | 0 | 0 | 0 | 0 | 9 | 0 | 0 | 12 | 0 | 16 | 0 | 0 | 0 | 24 | 0 | 0 | 0 | 0 | 103 | 0 | 0 | 0 | 2 | 0 | 277 | 37 | 197 | — |
| `profile` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 28 | 30 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 26 | 0 | 14 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 69 | 0 | 0 | 0 | 0 | 0 | 156 | 9 | 90 | 3/3 |
| `serverStatus` | partial | 21 | 7 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 30 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 10 | 0 | 16 | 0 | 141 | 20 | 237 | 8 | 46 | — |
| `shardConnPoolStats` | removed in 5.0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | — |
| `top` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 10 | 0 | 0 | 0 | 0 | 0 | 8 | 2 | 5 | — |
| `validate` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 3 | 0 | 3 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 79 | 0 | 0 | 0 | 0 | 0 | 61 | 23 | 30 | 5/5 |
| `validateDBMetadata` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 4 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 50 | 0 | 0 | 0 | 0 | 0 | 42 | 12 | 30 | 3/3 |
| `whatsmyuri` | partial, [internal](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/whatsmyuri.txt#L18) | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 3 | 0 | 0 | 0 | 0 | 0 | 2 | 1 | 1 | — |

### Outside the command index

| Command | Status | balanced-routers | certificate-users | columnstore-enabled | compress-disabled | compress-snappy | compress-snappy-zlib | compress-snappy-zstd | compress-zlib | compress-zstd | compress-zstd-zlib | compute | configured | depth-hundred | depth-minimum | historical-series | key-vault-replica | key-vault-write-concern | log-rename | log-reopen | no-scripting | oidc-local-peer | ping-both | ping-snappy | preset-router | private-shutdown | queryable-encryption | rank-fusion | replica | replicated-record-ids | router | sampled-queries | sampling | search-peer | secure | secure-replica | secure-router | session-store | shard-candidate | standalone | tls-files | two-routers | two-shard-routers | two-shards | voters | OK | Error | C events | Options |
|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|
| `getLastError` | removed in 5.1 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | — |
| `getMore` | partial | 2 | 0 | 0 | 32 | 32 | 32 | 32 | 32 | 32 | 32 | 7 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 359 | 0 | 64 | 3 | 0 | 3 | 0 | 0 | 0 | 3 | 0 | 439 | 0 | 0 | 14 | 292 | 4 | 1040 | 359 | 1411 | 4/4 |

### Query Plan Cache Commands

| Command | Status | balanced-routers | certificate-users | columnstore-enabled | compress-disabled | compress-snappy | compress-snappy-zlib | compress-snappy-zstd | compress-zlib | compress-zstd | compress-zstd-zlib | compute | configured | depth-hundred | depth-minimum | historical-series | key-vault-replica | key-vault-write-concern | log-rename | log-reopen | no-scripting | oidc-local-peer | ping-both | ping-snappy | preset-router | private-shutdown | queryable-encryption | rank-fusion | replica | replicated-record-ids | router | sampled-queries | sampling | search-peer | secure | secure-replica | secure-router | session-store | shard-candidate | standalone | tls-files | two-routers | two-shard-routers | two-shards | voters | OK | Error | C events | Options |
|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|
| `planCacheClear` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 3 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 31 | 0 | 0 | 0 | 0 | 0 | 19 | 15 | 24 | 5/5 |
| `planCacheClearFilters` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 3 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 26 | 0 | 0 | 0 | 0 | 0 | 16 | 13 | 19 | 5/5 |
| `planCacheListFilters` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 3 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 72 | 0 | 0 | 0 | 0 | 0 | 67 | 8 | 54 | 1/1 |
| `planCacheSetFilter` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 3 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 67 | 0 | 0 | 0 | 0 | 0 | 56 | 14 | 56 | 6/6 |

### Query and Write Operation Commands

| Command | Status | balanced-routers | certificate-users | columnstore-enabled | compress-disabled | compress-snappy | compress-snappy-zlib | compress-snappy-zstd | compress-zlib | compress-zstd | compress-zstd-zlib | compute | configured | depth-hundred | depth-minimum | historical-series | key-vault-replica | key-vault-write-concern | log-rename | log-reopen | no-scripting | oidc-local-peer | ping-both | ping-snappy | preset-router | private-shutdown | queryable-encryption | rank-fusion | replica | replicated-record-ids | router | sampled-queries | sampling | search-peer | secure | secure-replica | secure-router | session-store | shard-candidate | standalone | tls-files | two-routers | two-shard-routers | two-shards | voters | OK | Error | C events | Options |
|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|
| `bulkWrite` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 35 | 0 | 30 | 0 | 0 | 0 | 2 | 0 | 0 | 0 | 0 | 245 | 0 | 0 | 0 | 0 | 0 | 231 | 81 | 344 | 21/21 |
| `delete` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 51 | 0 | 175 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 378 | 0 | 0 | 0 | 21 | 6 | 455 | 173 | 616 | 10/10 |
| `find` | partial | 10 | 54 | 0 | 16 | 16 | 16 | 16 | 16 | 16 | 16 | 0 | 3 | 14 | 4 | 0 | 0 | 0 | 14 | 15 | 8 | 0 | 0 | 0 | 11 | 1 | 0 | 37 | 1701 | 5 | 1618 | 17 | 2 | 11 | 0 | 0 | 0 | 6 | 0 | 11881 | 0 | 14 | 13 | 5684 | 332 | 20283 | 1279 | 15171 | 22/22 |
| `findAndModify` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 48 | 0 | 262 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 807 | 0 | 0 | 0 | 19 | 5 | 920 | 221 | 987 | 15/15 |
| `insert` | partial | 10 | 8 | 0 | 32 | 32 | 32 | 32 | 32 | 32 | 32 | 0 | 1 | 8 | 4 | 0 | 0 | 0 | 0 | 0 | 7 | 0 | 0 | 0 | 3 | 1 | 0 | 37 | 1349 | 2 | 739 | 10 | 2 | 16 | 0 | 0 | 0 | 1 | 0 | 6305 | 0 | 8 | 24 | 616 | 160 | 9020 | 369 | 9038 | 6/6 |
| `update` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 8 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 85 | 0 | 181 | 0 | 1 | 0 | 0 | 0 | 0 | 0 | 0 | 2035 | 0 | 4 | 0 | 506 | 6 | 2633 | 184 | 2441 | 16/16 |

### Replication Commands

| Command | Status | balanced-routers | certificate-users | columnstore-enabled | compress-disabled | compress-snappy | compress-snappy-zlib | compress-snappy-zstd | compress-zlib | compress-zstd | compress-zstd-zlib | compute | configured | depth-hundred | depth-minimum | historical-series | key-vault-replica | key-vault-write-concern | log-rename | log-reopen | no-scripting | oidc-local-peer | ping-both | ping-snappy | preset-router | private-shutdown | queryable-encryption | rank-fusion | replica | replicated-record-ids | router | sampled-queries | sampling | search-peer | secure | secure-replica | secure-router | session-store | shard-candidate | standalone | tls-files | two-routers | two-shard-routers | two-shards | voters | OK | Error | C events | Options |
|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|
| `appendOplogNote` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 15 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 12 | 3 | 3 | 1/1 |
| `applyOps` | partial, [internal](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/applyOps.txt#L22) | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 41 | 0 | 0 | 0 | 0 | 0 | 1 | 0 | 0 | 0 | 0 | 4 | 0 | 0 | 0 | 0 | 0 | 18 | 28 | 1 | — |
| `hello` | partial | 22 | 6 | 0 | 16 | 16 | 16 | 16 | 16 | 16 | 16 | 0 | 0 | 0 | 0 | 0 | 1 | 1 | 0 | 0 | 0 | 0 | 0 | 0 | 2 | 0 | 1 | 0 | 62 | 0 | 99 | 10 | 4 | 0 | 47 | 2 | 2 | 2 | 43 | 236 | 28 | 3 | 5 | 323 | 98 | 1064 | 45 | 234 | — |
| `replSetAbortPrimaryCatchUp` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 1 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 6 | 1 | 6 | 1 | — |
| `replSetFreeze` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 10 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 9 | 13 | 6 | 4 | — |
| `replSetGetConfig` | partial | 1 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 1 | 1 | 0 | 0 | 0 | 0 | 0 | 0 | 1 | 0 | 1 | 0 | 43 | 0 | 1 | 0 | 1 | 0 | 0 | 0 | 0 | 1 | 2 | 0 | 0 | 1 | 2 | 2 | 28 | 83 | 3 | 27 | 2/2 |
| `replSetGetStatus` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 1 | 1 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 1 | 0 | 65 | 0 | 0 | 0 | 1 | 0 | 0 | 0 | 0 | 1 | 0 | 0 | 0 | 0 | 0 | 2 | 107 | 176 | 3 | 21 | — |
| `replSetInitiate` | partial | 1 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 1 | 1 | 0 | 0 | 0 | 0 | 0 | 0 | 1 | 0 | 1 | 0 | 2 | 0 | 1 | 0 | 1 | 0 | 0 | 1 | 1 | 1 | 2 | 0 | 0 | 1 | 2 | 2 | 13 | 29 | 3 | 1 | — |
| `replSetMaintenance` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 4 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 7 | 4 | 7 | 2 | — |
| `replSetReconfig` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 15 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 6 | 13 | 8 | 8 | 2/2 |
| `replSetResizeOplog` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 24 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 14 | 10 | 7 | 2/2 |
| `replSetStepDown` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 12 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 7 | 10 | 9 | 8 | 2/2 |
| `replSetSyncFrom` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 2 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 27 | 17 | 12 | 1 | — |

### Role Management Commands

| Command | Status | balanced-routers | certificate-users | columnstore-enabled | compress-disabled | compress-snappy | compress-snappy-zlib | compress-snappy-zstd | compress-zlib | compress-zstd | compress-zstd-zlib | compute | configured | depth-hundred | depth-minimum | historical-series | key-vault-replica | key-vault-write-concern | log-rename | log-reopen | no-scripting | oidc-local-peer | ping-both | ping-snappy | preset-router | private-shutdown | queryable-encryption | rank-fusion | replica | replicated-record-ids | router | sampled-queries | sampling | search-peer | secure | secure-replica | secure-router | session-store | shard-candidate | standalone | tls-files | two-routers | two-shard-routers | two-shards | voters | OK | Error | C events | Options |
|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|
| `createRole` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 15 | 0 | 15 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 223 | 0 | 0 | 0 | 0 | 0 | 204 | 49 | 291 | 7/7 |
| `dropAllRolesFromDatabase` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 7 | 0 | 7 | 0 | 0 | 0 | 1 | 0 | 0 | 0 | 0 | 13 | 0 | 0 | 0 | 0 | 0 | 25 | 3 | 5 | 2/2 |
| `dropRole` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 8 | 0 | 8 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 60 | 0 | 0 | 0 | 0 | 0 | 73 | 3 | 31 | 2/2 |
| `grantPrivilegesToRole` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 7 | 0 | 7 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 61 | 0 | 0 | 0 | 0 | 0 | 42 | 33 | 35 | 3/3 |
| `grantRolesToRole` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 7 | 0 | 7 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 37 | 0 | 0 | 0 | 0 | 0 | 26 | 25 | 28 | 3/3 |
| `invalidateUserCache` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 5 | 0 | 0 | 0 | 0 | 0 | 3 | 2 | 5 | — |
| `revokePrivilegesFromRole` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 7 | 0 | 7 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 54 | 0 | 0 | 0 | 0 | 0 | 37 | 31 | 38 | 3/3 |
| `revokeRolesFromRole` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 7 | 0 | 7 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 28 | 0 | 0 | 0 | 0 | 0 | 29 | 13 | 23 | 3/3 |
| `rolesInfo` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 522 | 0 | 0 | 0 | 0 | 0 | 517 | 5 | 349 | 4/4 |
| `updateRole` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 7 | 0 | 7 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 91 | 0 | 0 | 0 | 0 | 0 | 52 | 53 | 58 | 7/7 |

### Session Commands

| Command | Status | balanced-routers | certificate-users | columnstore-enabled | compress-disabled | compress-snappy | compress-snappy-zlib | compress-snappy-zstd | compress-zlib | compress-zstd | compress-zstd-zlib | compute | configured | depth-hundred | depth-minimum | historical-series | key-vault-replica | key-vault-write-concern | log-rename | log-reopen | no-scripting | oidc-local-peer | ping-both | ping-snappy | preset-router | private-shutdown | queryable-encryption | rank-fusion | replica | replicated-record-ids | router | sampled-queries | sampling | search-peer | secure | secure-replica | secure-router | session-store | shard-candidate | standalone | tls-files | two-routers | two-shard-routers | two-shards | voters | OK | Error | C events | Options |
|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|
| `abortTransaction` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 341 | 0 | 143 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 11 | 6 | 183 | 113 | 119 | — |
| `commitTransaction` | partial | 4 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 161 | 0 | 177 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 8 | 0 | 69 | 14 | 293 | 116 | 188 | — |
| `endSessions` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 410 | 0 | 100 | 0 | 0 | 0 | 0 | 0 | 0 | 11 | 0 | 0 | 0 | 4 | 0 | 55 | 5 | 571 | 14 | 108 | — |
| `killAllSessions` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 11 | 0 | 1 | 0 | 0 | 0 | 1 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 7 | 6 | 8 | — |
| `killAllSessionsByPattern` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 45 | 0 | 1 | 0 | 0 | 0 | 2 | 0 | 0 | 1 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 25 | 24 | 47 | — |
| `killSessions` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 21 | 0 | 5 | 0 | 0 | 0 | 0 | 0 | 0 | 1 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 13 | 14 | 12 | — |
| `refreshSessions` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 27 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 13 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 32 | 8 | 18 | — |
| `startSession` | partial | 8 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 424 | 0 | 105 | 0 | 0 | 0 | 0 | 0 | 0 | 18 | 0 | 0 | 0 | 4 | 0 | 73 | 5 | 635 | 2 | 38 | — |

### Sharding Commands

| Command | Status | balanced-routers | certificate-users | columnstore-enabled | compress-disabled | compress-snappy | compress-snappy-zlib | compress-snappy-zstd | compress-zlib | compress-zstd | compress-zstd-zlib | compute | configured | depth-hundred | depth-minimum | historical-series | key-vault-replica | key-vault-write-concern | log-rename | log-reopen | no-scripting | oidc-local-peer | ping-both | ping-snappy | preset-router | private-shutdown | queryable-encryption | rank-fusion | replica | replicated-record-ids | router | sampled-queries | sampling | search-peer | secure | secure-replica | secure-router | session-store | shard-candidate | standalone | tls-files | two-routers | two-shard-routers | two-shards | voters | OK | Error | C events | Options |
|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|
| `abortMoveCollection` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 2 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 4 | 0 | 2 | 4 | 2 | — |
| `abortReshardCollection` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 7 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 5 | 2 | 2 | — |
| `abortUnshardCollection` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 6 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 2 | 4 | 2 | — |
| `addShard` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 2 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 14 | 0 | 0 | 0 | 2 | 7 | 0 | 13 | 12 | 4 | 1/1 |
| `addShardToZone` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 16 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 12 | 4 | 6 | 1/1 |
| `analyzeShardKey` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 68 | 0 | 1 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 1 | 0 | 0 | 0 | 25 | 0 | 45 | 50 | 38 | — |
| `balancerCollectionStatus` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 12 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 6 | 0 | 16 | 2 | 5 | — |
| `balancerStart` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 1 | 0 | 0 | 0 | 0 | 0 | 36 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 49 | 3 | 85 | 4 | 5 | 1/1 |
| `balancerStatus` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 17 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 48 | 0 | 62 | 3 | 6 | — |
| `balancerStop` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 1 | 0 | 0 | 0 | 0 | 0 | 50 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 2 | 253 | 4 | 306 | 4 | 44 | 1/1 |
| `checkMetadataConsistency` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 17 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 109 | 0 | 118 | 8 | 9 | 4/4 |
| `cleanupOrphaned` | partial, [deprecated 8.0](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/cleanupOrphaned.txt#L27) | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 7 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 3 | 0 | 0 | 0 | 8 | 0 | 10 | 8 | 4 | — |
| `cleanupReshardCollection` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 3 | 0 | 0 | 0 | 1 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 1 | 1 | 4 | 1 | — |
| `clearJumboFlag` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 12 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 14 | 0 | 12 | 14 | 4 | 2/2 |
| `commitReshardCollection` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 1 | 0 | 0 | 0 | 0 | 0 | 9 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 8 | 2 | 2 | — |
| `configureCollectionBalancing` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 18 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 40 | 0 | 52 | 6 | 10 | 4/4 |
| `configureQueryAnalyzer` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 51 | 0 | 35 | 0 | 4 | 0 | 0 | 0 | 0 | 0 | 0 | 1 | 0 | 0 | 0 | 0 | 0 | 69 | 22 | 27 | 2/2 |
| `enableSharding` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 54 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 1 | 0 | 0 | 2 | 400 | 2 | 444 | 15 | 98 | 1/1 |
| `flushRouterConfig` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 12 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 10 | 2 | 3 | — |
| `getShardMap` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 4 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 1 | 0 | 3 | 2 | 1 | — |
| `isdbgrid` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 4 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 1 | 0 | 0 | 0 | 0 | 2 | 4 | 3 | 1 | — |
| `listShards` | partial | 2 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 2 | 0 | 0 | 0 | 0 | 0 | 58 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 16 | 1 | 0 | 3 | 6 | 154 | 8 | 246 | 4 | 31 | — |
| `mergeAllChunksOnShard` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 12 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 6 | 6 | 4 | 2/2 |
| `mergeChunks` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 31 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 18 | 13 | 11 | 1/1 |
| `moveChunk` | partial, [internal](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/moveChunk.txt#L21) | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 11 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 4 | 352 | 0 | 234 | 133 | 70 | 7/7 |
| `moveCollection` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 2 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 19 | 0 | 6 | 15 | 5 | 1/1 |
| `movePrimary` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 6 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 43 | 0 | 40 | 9 | 12 | — |
| `moveRange` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 7 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 59 | 0 | 28 | 38 | 29 | 6/6 |
| `refineCollectionShardKey` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 29 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 1 | 15 | 15 | 8 | 1/1 |
| `removeShard` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 1 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 22 | 0 | 19 | 4 | 2 | — |
| `removeShardFromZone` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 17 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 10 | 7 | 6 | 1/1 |
| `reshardCollection` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 5 | 0 | 0 | 0 | 0 | 0 | 55 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 2 | 14 | 47 | 8 | 7/7 |
| `setAllowMigrations` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 14 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 20 | 0 | 30 | 4 | 5 | 1/1 |
| `shardCollection` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 1 | 0 | 0 | 0 | 0 | 0 | 188 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 4 | 248 | 2 | 395 | 48 | 82 | 8/8 |
| `shardingState` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 2 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 25 | 5 | 0 | 0 | 3 | 60 | 0 | 92 | 3 | 2 | — |
| `split` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 64 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 4 | 427 | 0 | 477 | 18 | 81 | 3/3 |
| `transitionFromDedicatedConfigServer` | partial | 1 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 1 | 0 | 0 | 0 | 0 | 0 | 2 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 1 | 0 | 0 | 1 | 1 | 16 | 4 | 26 | 1 | 2 | — |
| `transitionToDedicatedConfigServer` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 2 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 106 | 0 | 105 | 2 | 2 | — |
| `unsetSharding` | removed in 5.0, [internal](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/unsetSharding.txt#L20) | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | — |
| `unshardCollection` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 16 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 3 | 0 | 3 | 16 | 4 | 1/1 |
| `updateZoneKeyRange` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 37 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 18 | 17 | 18 | 3/3 |

### User Management Commands

| Command | Status | balanced-routers | certificate-users | columnstore-enabled | compress-disabled | compress-snappy | compress-snappy-zlib | compress-snappy-zstd | compress-zlib | compress-zstd | compress-zstd-zlib | compute | configured | depth-hundred | depth-minimum | historical-series | key-vault-replica | key-vault-write-concern | log-rename | log-reopen | no-scripting | oidc-local-peer | ping-both | ping-snappy | preset-router | private-shutdown | queryable-encryption | rank-fusion | replica | replicated-record-ids | router | sampled-queries | sampling | search-peer | secure | secure-replica | secure-router | session-store | shard-candidate | standalone | tls-files | two-routers | two-shard-routers | two-shards | voters | OK | Error | C events | Options |
|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|
| `createUser` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 14 | 0 | 14 | 0 | 0 | 0 | 2 | 1 | 1 | 0 | 0 | 66 | 0 | 0 | 0 | 0 | 0 | 80 | 18 | 302 | 11/11 |
| `dropAllUsersFromDatabase` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 7 | 0 | 7 | 0 | 0 | 0 | 1 | 0 | 0 | 0 | 0 | 10 | 0 | 0 | 0 | 0 | 0 | 22 | 3 | 4 | 2/2 |
| `dropUser` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 7 | 0 | 7 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 12 | 0 | 0 | 0 | 0 | 0 | 23 | 3 | 5 | 2/2 |
| `grantRolesToUser` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 7 | 0 | 7 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 21 | 0 | 0 | 0 | 0 | 0 | 20 | 15 | 21 | 3/3 |
| `revokeRolesFromUser` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 7 | 0 | 7 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 22 | 0 | 0 | 0 | 0 | 0 | 21 | 15 | 22 | 3/3 |
| `updateUser` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 7 | 0 | 7 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 40 | 0 | 0 | 0 | 0 | 0 | 35 | 19 | 28 | 10/10 |
| `usersInfo` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 213 | 0 | 0 | 0 | 0 | 0 | 204 | 9 | 183 | 6/6 |

## Sharding metadata diagnostics

Every type has an offline catalog fixture. The separate `metadata-indexes` suite uses public index commands to exercise InconsistentIndex on two private shards. No other damaged catalog has deployment credit.

| Result type | Condition | Documented detail fields |
|---|---|---|
| `CollectionOptionsMismatch` | offline | `namespace`, `options` |
| `CollectionUUIDMismatch` | offline | `namespace`, `shard`, `localUUID`, `uuid` |
| `CorruptedChunkShardKey` | offline | `namespace`, `collectionUUID`, `chunk`, `shardKeyPattern` |
| `CorruptedZoneShardKey` | offline | `namespace`, `collectionUUID`, `zone`, `shardKeyPattern` |
| `HiddenShardedCollection` | offline | `namespace`, `collection` |
| `InconsistentIndex` | offline | `namespace`, `info` |
| `MisplacedCollection` | offline | `namespace`, `shard`, `localUUID` |
| `MissingLocalCollection` | offline | `namespace`, `uuid`, `shard` |
| `MissingRoutingTable` | offline | `namespace`, `collectionUUID` |
| `MissingShardKeyIndex` | offline | `namespace`, `shard`, `shardKey` |
| `RoutingTableMissingMaxKey` | offline | `namespace`, `collectionUUID`, `maxKeyObj`, `globalMax` |
| `RoutingTableMissingMinKey` | offline | `namespace`, `collectionUUID`, `minKeyObj`, `globalMin` |
| `RoutingTableRangeGap` | offline | `namespace`, `collectionUUID`, `chunkA`, `chunkB` |
| `RoutingTableRangeOverlap` | offline | `namespace`, `collectionUUID`, `chunkA`, `chunkB` |
| `ShardMissingCollectionRoutingInfo` | offline | `namespace`, `collectionUUID`, `shard` |
| `TrackedUnshardedCollectionHasInvalidKey` | offline | `namespace`, `uuid`, `shardKey` |
| `TrackedUnshardedCollectionHasMultipleChunks` | offline | `namespace`, `uuid`, `numChunks` |
| `ZonesRangeOverlap` | offline | `namespace`, `collectionUUID`, `zoneA`, `zoneB` |

## Operator pages

A citation can support a related rule. It does not establish complete operator semantics.

The manual has 317 role-specific declarations. The MQL indexes and shared tables contain 314 distinct typed references. Matching requires both role and symbol. The lists below retain unmatched records in both directions.

- References without a declaration include `pipeline $search`, `pipeline $searchMeta`, `pipeline $vectorSearch`.
- Declarations without a typed index reference include `expression $stdDevSamp`, `expression $sum`, `expression $unsetField`, `expression $vectorSearch`, `query $options`, `query $text`.
- Pages without a declaration include `aggregation/interface.txt`, `aggregation/queryStats/toggle-logging.txt`, `aggregation/search.txt`, `aggregation/searchMeta.txt`.

| Family | Cited | Without a citation |
|---|---|---|
| aggregation | 208 | 0 |
| expression | 17 | 0 |
| projection | 3 | 0 |
| query | 38 | 0 |
| update | 22 | 0 |
| window-functions | 32 | 0 |

### Operator inputs by role

Join declarations and index entries by role and symbol. Count an input once per role and symbol per raw request or required C command event. **OK** counts forms with at least one required successful command envelope, excluding explicit item errors. **C event** includes required started events on failure paths. **Declared** requires an occurrence and a rule citing its declaration page on the same step. **Stage text** counts only roles without a pipeline declaration where a rule on that step cites both the typed reference and the description of the stage on its page. No count implies a successful run or complete semantics.

| Role | Forms | OK | C event | Declared | Stage text |
|---|---|---|---|---|---|
| expression | 154 | 153 | 154 | 154 | 0 |
| group | 23 | 23 | 23 | 23 | 0 |
| pipeline | 47 | 47 | 47 | 44 | 3 |
| projection | 3 | 3 | 3 | 3 | 0 |
| query | 39 | 39 | 39 | 39 | 0 |
| update | 22 | 22 | 22 | 22 | 0 |
| window | 32 | 32 | 32 | 32 | 0 |

Forms without a required successful raw example include `expression $vectorSearch`.

Use `coverage --operator '$max'` to inspect the four separate roles of one name. The syntax walk skips stored payloads, quoted literals, explain wrappers, replies and unrecognized contexts. See the guide for the exact limits.

### Operator notices and uncited pages

Include every page with a scope or deprecation notice and every page lacking rule evidence. A source notice never contributes a witness. The aggregation interface page indexes four commands. The queryStats logging page gives redaction and record examples. The release test supplies the server log levels. The Atlas settings procedure has no command of its own.

| Page | Notice | Citing rules |
|---|---|---|
| `aggregation/accumulator.txt` | [deprecated 8.0](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/includes/server-side-js-deprecated.rst#L1) | 9 |
| `aggregation/function.txt` | [deprecated 8.0](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/includes/server-side-js-deprecated.rst#L1) | 4 |
| `aggregation/interface.txt` | [command index](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/operator/aggregation/interface.txt#L2) | 2 |
| `aggregation/listSearchIndexes.txt` | [Atlas only](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/includes/atlas-search-commands/atlas-only-db-command.rst#L3) | 5 |
| `aggregation/queryStats.txt` | [unsupported](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/includes/aggregation/queryStats/unsupported-warning.rst#L3) | 24 |
| `aggregation/queryStats/toggle-logging.txt` | [Atlas procedure](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/operator/aggregation/queryStats/toggle-logging.txt#L8), [Atlas logging policy](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/includes/aggregation/queryStats/logging-intro.rst#L1) | 1 |
| `aggregation/search.txt` | [Atlas Search index](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/operator/aggregation/search.txt#L10) | 9 |
| `aggregation/searchMeta.txt` | [Atlas only](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/operator/aggregation/searchMeta.txt#L25) | 2 |
| `aggregation/shardedDataDistribution.txt` | [mongos only](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/operator/aggregation/shardedDataDistribution.txt#L27) | 8 |
| `aggregation/substr.txt` | [deprecated 3.4](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/operator/aggregation/substr.txt#L21) | 4 |
| `aggregation/vectorSearch.txt` | [Atlas only](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/operator/aggregation/vectorSearch.txt#L15) | 9 |
| `query/where.txt` | [deprecated 8.0](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/includes/server-side-js-deprecated.rst#L1) | 6 |

## Server test commands

The [failpoint suite](README.md#test-commands) defines 19 separate histories. The public command table excludes this opt-in test interface.

## Driver specification sources

The [document inventory](inventory/driver_scope.jsonl) contains 163 text files, including 54 conversion notices. 32 of 32 explicit prose test sections intersect a rule citation. Of 3,611 lines with uppercase modal terms, 1,331 have no direct citation in the rule registry. These are [source locations](README.md#driver-specification-sources). Neither a citation nor an uncited line establishes a verdict.

Explicit prose test sections appear below. The count is the number of distinct rules citing any line of that section.

| Source section | Rules |
|---|---:|
| [auth/tests/README.md lines 49–89](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/auth/tests/README.md#L49-L89) | 1 |
| [auth/tests/mongodb-oidc.md lines 19–270](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/auth/tests/mongodb-oidc.md#L19-L270) | 13 |
| [auth/tests/mongodb-oidc.md lines 291–593](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/auth/tests/mongodb-oidc.md#L291-L593) | 13 |
| [bson-binary-vector/tests/README.md lines 58–120](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/bson-binary-vector/tests/README.md#L58-L120) | 5 |
| [bson-corpus/bson-corpus.md lines 233–369](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/bson-corpus/bson-corpus.md#L233-L369) | 5 |
| [change-streams/tests/README.md lines 163–248](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/change-streams/tests/README.md#L163-L248) | 32 |
| [client-backpressure/tests/README.md lines 13–188](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/client-backpressure/tests/README.md#L13-L188) | 12 |
| [client-side-encryption/tests/README.md lines 344–4647](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/client-side-encryption/tests/README.md#L344-L4647) | 33 |
| [client-side-operations-timeout/tests/README.md lines 19–648](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/client-side-operations-timeout/tests/README.md#L19-L648) | 18 |
| [command-logging-and-monitoring/tests/README.md lines 15–59](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/command-logging-and-monitoring/tests/README.md#L15-L59) | 4 |
| [connection-monitoring-and-pooling/tests/README.md lines 13–23](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/connection-monitoring-and-pooling/tests/README.md#L13-L23) | 3 |
| [connection-string/tests/README.md lines 108–143](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/connection-string/tests/README.md#L108-L143) | 6 |
| [crud/tests/README.md lines 11–1028](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/crud/tests/README.md#L11-L1028) | 38 |
| [gridfs/tests/README.md lines 30–58](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/gridfs/tests/README.md#L30-L58) | 1 |
| [initial-dns-seedlist-discovery/initial-dns-seedlist-discovery.md lines 345–348](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/initial-dns-seedlist-discovery/initial-dns-seedlist-discovery.md#L345-L348) | 1 |
| [initial-dns-seedlist-discovery/tests/README.md lines 19–206](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/initial-dns-seedlist-discovery/tests/README.md#L19-L206) | 20 |
| [mongodb-handshake/tests/README.md lines 3–158](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/mongodb-handshake/tests/README.md#L3-L158) | 10 |
| [mongodb-handshake/tests/README.md lines 159–671](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/mongodb-handshake/tests/README.md#L159-L671) | 7 |
| [open-telemetry/open-telemetry.md lines 777–782](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/open-telemetry/open-telemetry.md#L777-L782) | 1 |
| [open-telemetry/tests/README.md lines 36–332](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/open-telemetry/tests/README.md#L36-L332) | 18 |
| [polling-srv-records-for-mongos-discovery/tests/README.md lines 31–252](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/polling-srv-records-for-mongos-discovery/tests/README.md#L31-L252) | 9 |
| [public-suffix-list/tests/README.md lines 6–48](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/public-suffix-list/tests/README.md#L6-L48) | 2 |
| [retryable-reads/tests/README.md lines 13–322](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/retryable-reads/tests/README.md#L13-L322) | 14 |
| [retryable-writes/tests/README.md lines 68–516](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/retryable-writes/tests/README.md#L68-L516) | 25 |
| [server-discovery-and-monitoring/tests/README.md lines 151–239](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/server-discovery-and-monitoring/tests/README.md#L151-L239) | 3 |
| [server-selection/server-selection-tests.md lines 199–242](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/server-selection/server-selection-tests.md#L199-L242) | 1 |
| [sessions/tests/README.md lines 41–284](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/sessions/tests/README.md#L41-L284) | 43 |
| [socks5-support/tests/README.md lines 25–54](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/socks5-support/tests/README.md#L25-L54) | 3 |
| [transactions-convenient-api/tests/README.md lines 14–112](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/transactions-convenient-api/tests/README.md#L14-L112) | 8 |
| [transactions/tests/README.md lines 13–75](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/transactions/tests/README.md#L13-L75) | 4 |
| [transactions/tests/README.md lines 76–80](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/transactions/tests/README.md#L76-L80) | 2 |
| [transactions/tests/README.md lines 81–97](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/transactions/tests/README.md#L81-L97) | 1 |

### Driver test plans

Of 42 headings, 18 have an example that cites the plan directly, 22 point to a file cited by the example, and 2 have only a related example in the same family. 0 have no selected example. Each row is an entry point for review. It gives no pass or completeness credit. See [how to read these links](README.md#driver-specification-sources).

| Source plan | Source relationship | Example | Review notes |
|---|---|---|---|
| [auth/auth.md lines 1851–1930](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/auth/auth.md#L1851-L1930) | direct | `client.scram_negotiate` | Explicit and negotiated credentials, failure class, preparation and handshake counters. Iteration checks are separate. |
| [bson-binary-encrypted/binary-encrypted.md lines 85–88](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/bson-binary-encrypted/binary-encrypted.md#L85-L88) | linked via [client-side-encryption.md](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/client-side-encryption/client-side-encryption.md) | `client.vault_explicit` | The plan delegates to client-side encryption. |
| [bson-binary-uuid/uuid.md lines 172–280](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/bson-binary-uuid/uuid.md#L172-L280) | direct | `client.uuid_explicit` | Explicit and implicit conversions have separate checks. |
| [bson-binary-vector/bson-binary-vector.md lines 239–242](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/bson-binary-vector/bson-binary-vector.md#L239-L242) | linked via [README.md](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/bson-binary-vector/tests/README.md) | `client.vector_storage` | See the vector fixtures and the independent array conversions. |
| [bson-corpus/bson-corpus.md lines 42–232](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/bson-corpus/bson-corpus.md#L42-L232) | direct | `client.corpus_canonical` | The corpus separates valid input, decode errors and parse errors. |
| [bson-objectid/objectid.md lines 75–88](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/bson-objectid/objectid.md#L75-L88) | direct | `client.oid_unsigned` | Include the high timestamp bit. |
| [causal-consistency/causal-consistency.md lines 281–373](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/causal-consistency/causal-consistency.md#L281-L373) | direct | `client.operation_time` | Track clocks independently of causal read concern. |
| [change-streams/change-streams.md lines 1011–1014](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/change-streams/change-streams.md#L1011-L1014) | linked via [README.md](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/change-streams/tests/README.md) | `client.stream_token` | Resume tokens are distinct from stored change documents. |
| [client-backpressure/client-backpressure.md lines 283–286](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/client-backpressure/client-backpressure.md#L283-L286) | linked via [README.md](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/client-backpressure/tests/README.md) | `client.fault_adaptive_insert` | The companion plan supplies retry schedules. |
| [client-side-encryption/client-side-encryption.md lines 2063–2066](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/client-side-encryption/client-side-encryption.md#L2063-L2066) | linked via [README.md](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/client-side-encryption/tests/README.md) | `client.range_prose` | Range checks use a private key vault. Provider-dependent cases have separate prerequisites. |
| [client-side-operations-timeout/client-side-operations-timeout.md lines 444–447](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/client-side-operations-timeout/client-side-operations-timeout.md#L444-L447) | linked via [README.md](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/client-side-operations-timeout/tests/README.md) | `client.timeout_insert_batches` | Track timeout budgets through batches. |
| [collation/collation.md lines 146–154](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/collation/collation.md#L146-L154) | direct | `client.collated_drop` | Named deletion among equal keys with different collations. The broader method list has separate coverage. |
| [compression/OP_COMPRESSED.md lines 193–312](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/compression/OP_COMPRESSED.md#L193-L312) | direct | `client.codec_ping` | Check the example URI order against the advertised server set. |
| [connection-monitoring-and-pooling/connection-monitoring-and-pooling.md lines 1218–1221](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/connection-monitoring-and-pooling/connection-monitoring-and-pooling.md#L1218-L1221) | linked via [README.md](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/connection-monitoring-and-pooling/tests/README.md) | `client.pool_subscription` | The companion plan includes event subscriptions. |
| [connection-string/connection-string-spec.md lines 399–402](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/connection-string/connection-string-spec.md#L399-L402) | linked via [README.md](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/connection-string/tests/README.md) | `client.uri_parse` | Use parser fixtures before network activity. |
| [crud/bulk-write.md lines 856–864](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/crud/bulk-write.md#L856-L864) | linked via [README.md](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/crud/tests/README.md) | `client.bulk_profile` | The bulk write section points at the CRUD tests. |
| [crud/crud.md lines 2518–2521](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/crud/crud.md#L2518-L2521) | linked via [README.md](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/crud/tests/README.md) | `client.bulk_profile` | The same companion file also contains non-bulk cases. |
| [dbref/dbref.md lines 146–269](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/dbref/dbref.md#L146-L269) | direct | `client.dbref_basic` | Separate decoding and encoding. |
| [enumerate-collections/enumerate-collections.md lines 243–274](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/enumerate-collections/enumerate-collections.md#L243-L274) | direct | `client.list_collections_capped` | Check both the filter and the implicit nameOnly setting. |
| [enumerate-databases/enumerate-databases.md lines 175–202](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/enumerate-databases/enumerate-databases.md#L175-L202) | direct | `client.inventory_databases` | String and document results use separate methods. |
| [extended-json/extended-json.md lines 320–324](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/extended-json/extended-json.md#L320-L324) | linked via [bson-corpus.md](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/bson-corpus/bson-corpus.md) | `client.corpus_canonical` | The plan points at the corpus. Printed field order has a separate check. |
| [gridfs/gridfs-spec.md lines 919–922](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/gridfs/gridfs-spec.md#L919-L922) | related | `grid.index` | The plan itself is marked TBD. The bucket index rule comes from other text. |
| [index-management/tests/README.md lines 5–361](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/index-management/tests/README.md#L5-L361) | direct | `client.inventory_indexes` | The opening index tests and the hosted search cases have different prerequisites. |
| [initial-dns-seedlist-discovery/initial-dns-seedlist-discovery.md lines 343–355](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/initial-dns-seedlist-discovery/initial-dns-seedlist-discovery.md#L343-L355) | direct | `client.uri_srv_domain` | The heading links to seed discovery and connection string tests. |
| [logging/logging.md lines 284–289](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/logging/logging.md#L284-L289) | related | `client.log_setup` | Logging assertions appear under multiple specifications. |
| [max-staleness/max-staleness.md lines 295–298](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/max-staleness/max-staleness.md#L295-L298) | linked via [max-staleness-tests.md](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/max-staleness/max-staleness-tests.md) | `client.lag_cadence` | The companion file is named in inline code. |
| [message/OP_MSG.md lines 357–366](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/message/OP_MSG.md#L357-L366) | direct | `client.message_sizes` | Check the small and maximum-sized pair in a single request per write group. |
| [ocsp-support/ocsp-support.md lines 241–244](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/ocsp-support/ocsp-support.md#L241-L244) | linked via [README.md](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/ocsp-support/tests/README.md) | `client.ocsp_revoked_staple` | The plan points to the private certificate status matrix. |
| [ocsp-support/tests/README.md lines 1–162](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/ocsp-support/tests/README.md#L1-L162) | direct | `client.ocsp_required_unavailable` | Each of the 72 Linux cases has a private certificate chain and a fresh client and server. |
| [open-telemetry/open-telemetry.md lines 564–567](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/open-telemetry/open-telemetry.md#L564-L567) | linked via [README.md](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/open-telemetry/tests/README.md) | `client.trace_on` | The companion covers tracing controls and operation attributes. |
| [polling-srv-records-for-mongos-discovery/polling-srv-records-for-mongos-discovery.md lines 137–140](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/polling-srv-records-for-mongos-discovery/polling-srv-records-for-mongos-discovery.md#L137-L140) | linked via [README.md](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/polling-srv-records-for-mongos-discovery/tests/README.md) | `client.uri_dns_host_limit` | Inspect the named host limit cases under polling. |
| [public-suffix-list/public-suffix-list.md lines 113–119](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/public-suffix-list/public-suffix-list.md#L113-L119) | linked via [README.md](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/public-suffix-list/tests/README.md) | `client.uri_psl_optional` | Track the optional implementation separately from domain validation. |
| [read-write-concern/read-write-concern.md lines 490–507](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/read-write-concern/read-write-concern.md#L490-L507) | direct | `client.concern_reader` | Read and write helper omissions, overrides and inheritance. Separate response injection checks concern errors. |
| [retryable-reads/retryable-reads.md lines 411–417](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/retryable-reads/retryable-reads.md#L411-L417) | linked via [README.md](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/retryable-reads/tests/README.md) | `client.fault_retry_read_limit` | Check the retry limit and endpoint separately. |
| [retryable-writes/retryable-writes.md lines 505–521](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/retryable-writes/retryable-writes.md#L505-L521) | direct | `retry.repeat` | Include post-write reply loss and retry identity. |
| [server-discovery-and-monitoring/server-discovery-and-monitoring-tests.md lines 1–221](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/server-discovery-and-monitoring/server-discovery-and-monitoring-tests.md#L1-L221) | direct | `client.secondary_seed_discover` | Secondary-only seeds and topology choices. Separate from the JSON phases, error sequences and monitor timing. |
| [server-selection/server-selection-tests.md lines 1–252](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/server-selection/server-selection-tests.md#L1-L252) | direct | `client.helper_router_load` | The router sample addresses the prose section only. |
| [server-selection/server-selection.md lines 1313–1317](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/server-selection/server-selection.md#L1313-L1317) | linked via [server-selection-tests.md](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/server-selection/server-selection-tests.md) | `client.helper_router_load` | The plan points to a separate file with topology-dependent tests. |
| [sessions/driver-sessions.md lines 798–801](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/sessions/driver-sessions.md#L798-L801) | linked via [README.md](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/sessions/tests/README.md) | `client.session_pool_discard` | Separate discarding sessions from reusing them. |
| [transactions-convenient-api/transactions-convenient-api.md lines 319–322](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/transactions-convenient-api/transactions-convenient-api.md#L319-L322) | linked via [README.md](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/transactions-convenient-api/tests/README.md) | `client.callback_failure` | A failed callback is distinct from a failed commit. |
| [transactions/transactions.md lines 818–823](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/transactions/transactions.md#L818-L823) | linked via [README.md](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/transactions/tests/README.md) | `client.transaction_two_routers` | Router tests need an independent routed deployment. |
| [uri-options/uri-options.md lines 147–150](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/uri-options/uri-options.md#L147-L150) | linked via [README.md](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/uri-options/tests/README.md) | `client.uri_options` | Compare typed options as well as parse results. |

### Driver requirement review

The [line review](driver-review.md) accounts for 3,857 of 3,857 candidate lines in 92 of 92 documents containing these terms. The total includes 246 lines in code blocks. A line can contain more than one requirement or just part of one. Review status is separate from execution and pass rates.
Of 1,038 review entries, 0 are open, 406 are partial and 38 record a dispute. See the [source breakdown](driver-review.md#review-queue) for the individual decisions.

### CRUD driver signatures

Two [source files](inventory/crud_declarations.jsonl) contribute 20 method signatures, 236 fields and 5 enum values. Their declaration comments contain 102 lines with uppercase modal terms outside the prose scan.

The [bindings](inventory/crud_bindings.jsonl) count an option separately for each receiver and method or write model. Later-version options and the updateMany sort error are separate. Submitted counts distinct option names in the final operations of 109 [published programs](inventory/crud_programs.jsonl), including their nested models. This column omits other programs and contains no execution verdicts. A C route may require additional arguments or a generic command.

Paired counts 183 of 183 current or deprecated option positions with a separate [set and omit control](mongo80/crud_pairs.py) in `crud-arguments`. Deprecated inputs can require rejection. The counts describe scheduled checks. See the audit for results.
The separate updateMany sort contrast includes a required server error and raw command controls.

The excluded querySettings position is shared through CountOptions. Only countDocuments can use it on a later server. All application commands in these pairs exclude rawData and any declared querySettings field.

| Declaration | Current | Deprecated | Later | Excluded | Error | Submitted | Paired | C route |
|---|---:|---:|---:|---:|---:|---:|---:|---|
| [`Collection.aggregate`](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/crud/crud.md#L148) | 9 | 0 | 2 | 0 | 0 | 4 | 9 | `mongoc_collection_aggregate` |
| [`Collection.count`](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/crud/crud.md#L158) | 6 | 0 | 1 | 1 | 0 | 0 | 6 | `mongoc_collection_read_command_with_opts` |
| [`Collection.countDocuments`](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/crud/crud.md#L168) | 6 | 0 | 2 | 0 | 0 | 1 | 6 | `mongoc_collection_count_documents` |
| [`Collection.estimatedDocumentCount`](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/crud/crud.md#L176) | 2 | 0 | 1 | 0 | 0 | 0 | 2 | `mongoc_collection_estimated_document_count` |
| [`Collection.distinct`](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/crud/crud.md#L186) | 4 | 0 | 2 | 0 | 0 | 0 | 4 | `mongoc_collection_read_command_with_opts` |
| [`Collection.find`](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/crud/crud.md#L196) | 19 | 3 | 2 | 0 | 0 | 4 | 22 | `mongoc_collection_find_with_opts` |
| [`Collection.findOne`](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/crud/crud.md#L203) | 15 | 3 | 2 | 0 | 0 | 0 | 18 | `mongoc_collection_find_with_opts`, `mongoc_cursor_next` |
| [`Database.aggregate`](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/crud/crud.md#L218) | 9 | 0 | 2 | 0 | 0 | 0 | 9 | `mongoc_database_aggregate` |
| [`Collection.bulkWrite`](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/crud/crud.md#L978) | 4 | 0 | 1 | 0 | 0 | 0 | 4 | `mongoc_collection_create_bulk_operation_with_opts`, `mongoc_bulk_operation_execute` |
| [`Collection.insertOne`](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/crud/crud.md#L987) | 2 | 0 | 1 | 0 | 0 | 1 | 2 | `mongoc_collection_insert_one` |
| [`Collection.insertMany`](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/crud/crud.md#L1002) | 3 | 0 | 1 | 0 | 0 | 1 | 3 | `mongoc_collection_insert_many` |
| [`Collection.deleteOne`](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/crud/crud.md#L1010) | 4 | 0 | 1 | 0 | 0 | 3 | 4 | `mongoc_collection_delete_one` |
| [`Collection.deleteMany`](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/crud/crud.md#L1018) | 4 | 0 | 1 | 0 | 0 | 3 | 4 | `mongoc_collection_delete_many` |
| [`Collection.replaceOne`](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/crud/crud.md#L1026) | 7 | 0 | 1 | 0 | 0 | 4 | 7 | `mongoc_collection_replace_one` |
| [`Collection.updateOne`](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/crud/crud.md#L1034) | 8 | 0 | 1 | 0 | 0 | 4 | 8 | `mongoc_collection_update_one` |
| [`Collection.updateMany`](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/crud/crud.md#L1042) | 7 | 0 | 1 | 0 | 1 | 3 | 7 | `mongoc_collection_update_many` |
| [`Collection.WriteModel.insertOne`](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/crud/crud.md#L1440) | 0 | 0 | 0 | 0 | 0 | 0 | 0 | `mongoc_bulk_operation_insert_with_opts` |
| [`Collection.WriteModel.deleteOne`](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/crud/crud.md#L1450) | 2 | 0 | 0 | 0 | 0 | 0 | 2 | `mongoc_bulk_operation_remove_one_with_opts` |
| [`Collection.WriteModel.deleteMany`](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/crud/crud.md#L1481) | 2 | 0 | 0 | 0 | 0 | 0 | 2 | `mongoc_bulk_operation_remove_many_with_opts` |
| [`Collection.WriteModel.replaceOne`](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/crud/crud.md#L1512) | 4 | 0 | 0 | 0 | 0 | 0 | 4 | `mongoc_bulk_operation_replace_one_with_opts` |
| [`Collection.WriteModel.updateOne`](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/crud/crud.md#L1568) | 5 | 0 | 0 | 0 | 0 | 0 | 5 | `mongoc_bulk_operation_update_one_with_opts` |
| [`Collection.WriteModel.updateMany`](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/crud/crud.md#L1633) | 4 | 0 | 0 | 0 | 0 | 0 | 4 | `mongoc_bulk_operation_update_many_with_opts` |
| [`Collection.findOneAndDelete`](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/crud/crud.md#L2044) | 7 | 0 | 1 | 0 | 0 | 3 | 7 | `mongoc_collection_find_and_modify_with_opts` |
| [`Collection.findOneAndReplace`](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/crud/crud.md#L2053) | 10 | 0 | 1 | 0 | 0 | 3 | 10 | `mongoc_collection_find_and_modify_with_opts` |
| [`Collection.findOneAndUpdate`](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/crud/crud.md#L2062) | 11 | 0 | 1 | 0 | 0 | 4 | 11 | `mongoc_collection_find_and_modify_with_opts` |
| [`MongoClient.bulkWrite`](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/crud/bulk-write.md#L31) | 6 | 0 | 1 | 0 | 0 | 6 | 6 | `mongoc_client_bulkwrite_new`, `mongoc_bulkwrite_execute` |
| [`MongoClient.WriteModel.insertOne`](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/crud/bulk-write.md#L46) | 0 | 0 | 0 | 0 | 0 | 0 | 0 | `mongoc_bulkwrite_append_insertone` |
| [`MongoClient.WriteModel.updateOne`](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/crud/bulk-write.md#L53) | 5 | 0 | 0 | 0 | 0 | 5 | 5 | `mongoc_bulkwrite_append_updateone` |
| [`MongoClient.WriteModel.updateMany`](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/crud/bulk-write.md#L103) | 4 | 0 | 0 | 0 | 0 | 3 | 4 | `mongoc_bulkwrite_append_updatemany` |
| [`MongoClient.WriteModel.replaceOne`](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/crud/bulk-write.md#L145) | 4 | 0 | 0 | 0 | 0 | 4 | 4 | `mongoc_bulkwrite_append_replaceone` |
| [`MongoClient.WriteModel.deleteOne`](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/crud/bulk-write.md#L188) | 2 | 0 | 0 | 0 | 0 | 2 | 2 | `mongoc_bulkwrite_append_deleteone` |
| [`MongoClient.WriteModel.deleteMany`](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/crud/bulk-write.md#L210) | 2 | 0 | 0 | 0 | 0 | 2 | 2 | `mongoc_bulkwrite_append_deletemany` |

## Published C driver tests

The [server fault suite](README.md#server-faults) exercises 314 published libmongoc cases with a private standalone or replica set. Each installation has a separate assertion link. The default suite excludes these controls.

The [router fault suite](README.md#router-faults) targets 71 transactions on two private routers. Two equivalent runner examples share declared histories.

The [discovery fault suite](README.md#discovery-faults) runs 28 pool programs with a separate control client. Each checks installation, entry counts and cleanup.

The [pool fault suite](README.md#pool-faults) observes 18 pool programs under installed server faults. Its public callbacks come from the Python observer.

The [driver helper suite](README.md#driver-helpers) adds 892 public API programs. The C driver retains its own verdict and capability limits.

The [authenticated retry suite](README.md#authenticated-retries) has 78 pool observer programs plus replica setup. The literal network failures and the extra code 91 controls keep separate verdicts.

The [authentication monitoring suite](README.md#authentication-monitoring) runs 11 authenticated standalone programs. These check public pool and server discovery events separately from the replica retry cases.

The [balanced pool suite](README.md#load-balanced-services) checks 36 programs on one or two private services. The observer reports pool events even when the C runner omits them.

The separate [pool event suite](README.md#pool-events) covers 31 published cases with a second driver. Run it explicitly. The default deployment and libmongoc totals exclude those programs.

The 435 unified files contain 1629 cases and 3890 operation nodes, including callbacks and thread bodies. Candidate means the published requirements admit an ordinary single, replica or sharded 8.0 deployment. Conditional cases require a different topology or additional settings. A source audit checks selected assertions against the model offline. Named history counts audited cases linked to a deployment or a synthetic peer. A link records an executable obligation, independent of its verdict. See [the case index](README.md#published-driver-cases) for scope and source links.

| Suite group | Cases | Candidate | Conditional | Other version | No common topology | Author skip | Runner exclusion | Source audit | Named history |
|---|---|---|---|---|---|---|---|---|---|
| auth | 6 | 0 | 6 | 0 | 0 | 0 | 0 | 6 | 6 |
| backpressure | 103 | 103 | 0 | 0 | 0 | 0 | 9 | 103 | 103 |
| causal_consistency | 18 | 18 | 0 | 0 | 0 | 0 | 1 | 18 | 18 |
| change_streams | 88 | 67 | 0 | 21 | 0 | 0 | 0 | 67 | 67 |
| client_side_encryption | 422 | 0 | 405 | 13 | 0 | 4 | 0 | 34 | 34 |
| collection-management | 9 | 9 | 0 | 0 | 0 | 0 | 0 | 9 | 9 |
| command-logging-and-monitoring | 68 | 58 | 1 | 9 | 0 | 0 | 2 | 59 | 59 |
| command_monitoring | 22 | 16 | 0 | 6 | 0 | 0 | 0 | 16 | 16 |
| crud | 364 | 238 | 0 | 126 | 0 | 0 | 0 | 238 | 238 |
| gridfs | 6 | 6 | 0 | 0 | 0 | 0 | 2 | 6 | 6 |
| index-management | 13 | 13 | 0 | 0 | 0 | 0 | 0 | 13 | 13 |
| load_balancers | 39 | 2 | 36 | 0 | 0 | 1 | 4 | 38 | 38 |
| mongodb-handshake | 1 | 1 | 0 | 0 | 0 | 0 | 0 | 1 | 1 |
| read_write_concern | 33 | 28 | 5 | 0 | 0 | 0 | 5 | 33 | 33 |
| retryable_reads | 68 | 36 | 32 | 0 | 0 | 0 | 21 | 68 | 68 |
| retryable_writes | 77 | 54 | 20 | 3 | 0 | 0 | 0 | 74 | 74 |
| server_discovery_and_monitoring | 54 | 43 | 9 | 2 | 0 | 0 | 48 | 52 | 52 |
| server_selection | 11 | 10 | 1 | 0 | 0 | 0 | 0 | 11 | 11 |
| sessions | 31 | 28 | 0 | 3 | 0 | 0 | 2 | 28 | 28 |
| transactions | 93 | 91 | 0 | 0 | 0 | 2 | 0 | 91 | 91 |
| unified | 62 | 52 | 4 | 5 | 0 | 1 | 4 | 52 | 52 |
| versioned_api | 41 | 37 | 4 | 0 | 0 | 0 | 0 | 41 | 41 |
| Total | 1629 | 910 | 523 | 188 | 0 | 8 | 98 | 1058 | 1058 |

The [C runner exclusions](README.md#c-runner-exclusions) are an independent column. Of 69 static selectors, 2 repeat an earlier entry and 3 have no match in this corpus. The rest cover 98 cases, including 81 ordinary candidates and 96 cases with a named contract history. A runner exclusion leaves the contract obligation in place.

### Published assertions

The [assertion index](README.md#published-assertions) records 8,705 source locations. Each operation contributes a result, error, expected success or explicit ignore. Group rows check sequence requirements, including groups that require silence. Individual events and log messages have separate rows. Modeled means the source assertion has a reviewed mapping to the executable contract. Partial covers a narrower observation. Open includes linked cases awaiting assertion review. Gated includes unmet prerequisites and version exclusions. Execution verdicts are separate.

| Kind | Sites | Modeled | Partial | Open | Gated | Ignored |
|---|---|---|---|---|---|---|
| success | 2269 | 1656 | 0 | 0 | 613 | 0 |
| result | 921 | 564 | 0 | 0 | 357 | 0 |
| error | 698 | 429 | 0 | 0 | 269 | 0 |
| ignored | 2 | 0 | 0 | 0 | 0 | 2 |
| eventGroups | 1201 | 888 | 0 | 0 | 313 | 0 |
| events | 2953 | 2248 | 0 | 0 | 705 | 0 |
| expectLogMessages | 50 | 47 | 0 | 0 | 3 | 0 |
| messages | 144 | 136 | 0 | 0 | 8 | 0 |
| outcome | 467 | 335 | 0 | 0 | 132 | 0 |
| Total | 8705 | 6303 | 0 | 0 | 2400 | 2 |

| Suite group | Sites | Modeled | Partial | Open | Gated | Ignored |
|---|---|---|---|---|---|---|
| auth | 33 | 33 | 0 | 0 | 0 | 0 |
| backpressure | 799 | 799 | 0 | 0 | 0 | 0 |
| causal_consistency | 92 | 92 | 0 | 0 | 0 | 0 |
| change_streams | 537 | 383 | 0 | 0 | 154 | 0 |
| client_side_encryption | 1812 | 137 | 0 | 0 | 1675 | 0 |
| collection-management | 60 | 60 | 0 | 0 | 0 | 0 |
| command-logging-and-monitoring | 319 | 277 | 0 | 0 | 42 | 0 |
| command_monitoring | 99 | 73 | 0 | 0 | 26 | 0 |
| crud | 1248 | 834 | 0 | 0 | 414 | 0 |
| gridfs | 21 | 21 | 0 | 0 | 0 | 0 |
| index-management | 39 | 39 | 0 | 0 | 0 | 0 |
| load_balancers | 492 | 489 | 0 | 0 | 2 | 1 |
| mongodb-handshake | 8 | 8 | 0 | 0 | 0 | 0 |
| read_write_concern | 70 | 70 | 0 | 0 | 0 | 0 |
| retryable_reads | 618 | 618 | 0 | 0 | 0 | 0 |
| retryable_writes | 497 | 480 | 0 | 0 | 17 | 0 |
| server_discovery_and_monitoring | 534 | 520 | 0 | 0 | 14 | 0 |
| server_selection | 64 | 64 | 0 | 0 | 0 | 0 |
| sessions | 191 | 188 | 0 | 0 | 3 | 0 |
| transactions | 715 | 683 | 0 | 0 | 32 | 0 |
| unified | 312 | 290 | 0 | 0 | 21 | 1 |
| versioned_api | 145 | 145 | 0 | 0 | 0 | 0 |
| Total | 8705 | 6303 | 0 | 0 | 2400 | 2 |

The [conditional contracts](inventory/conditional.jsonl) cover the remaining 375 conditional cases and 1,616 gated assertion sites. 327 cases link to 171 distinct local histories for separate checks. 39 server controls cover 61 operations in 48 other cases. The original prerequisites stay in effect. A successful control leaves the published case gated.

## C driver entry points

Local C programs select 133 additional libmongoc entry points and 43 libbson functions for [time](inventory/bson_time.jsonl), [vectors](inventory/bson_vector_api.jsonl), [BSON prose](inventory/bson_prose_api.jsonl) and the [corpus](inventory/bson_corpus_api.jsonl) outside the deployment totals. The URI runner excludes 22 [published cases](inventory/uri_cases.jsonl). The local results carry no deployment credit.

| Local suite | Programs | API calls | Distinct functions |
|---|---|---|---|
| bson-corpus | 2154 | 2154 | 5 |
| bson-prose | 207 | 3963 | 20 |
| bson-time | 13 | 70 | 10 |
| bson-vectors | 26 | 94 | 11 |
| dns-order | 10 | 10 | 1 |
| dns-poll | 17 | 58 | 3 |
| dns-psl | 13 | 33 | 3 |
| dns-public | 67 | 143 | 3 |
| dns-seeds | 65 | 133 | 3 |
| dns-srv | 64 | 230 | 8 |
| dns-txt | 15 | 50 | 6 |
| driver-runtime | 1 | 13 | 7 |
| library | 1030 | 4433 | 87 |
| log-settings | 9 | 208 | 12 |
| socket-calls | 10 | 250 | 27 |
| tls-streams | 8 | 286 | 24 |
| uri-controls | 34 | 157 | 16 |
| uri-disclosure | 140 | 560 | 4 |
| uri-parser | 313 | 1057 | 21 |
| uri-prose | 14 | 32 | 7 |
| uri-release | 60 | 153 | 9 |
| uri-settings | 367 | 1611 | 47 |
| uri-typed | 25 | 49 | 4 |


The separate `driver-model` check has 294 cases covering 95 rules against a synthetic peer. They are excluded from deployment, command and call totals.

| Driver suite | C entry point | Cases |
|---|---|---|
| api | `mongoc_database_command_simple, mongoc_client_set_server_api` | 10 |
| bulk-cleanup | `mongoc_bulkwrite_execute` | 4 |
| bulk-errors | `mongoc_bulkwrite_execute` | 3 |
| commit | `mongoc_client_session_with_transaction` | 12 |
| concern-events | `mongoc_collection_insert_one, mongoc_apm_callbacks_new, mongoc_apm_set_command_started_cb, mongoc_apm_set_command_succeeded_cb, mongoc_apm_set_command_failed_cb, mongoc_client_set_apm_callbacks, mongoc_apm_callbacks_destroy` | 1 |
| count | `mongoc_collection_estimated_document_count` | 2 |
| error-api | `mongoc_client_set_error_api, mongoc_collection_insert_one` | 3 |
| exhaust | `mongoc_collection_find_with_opts` | 10 |
| grid-reject | `mongoc_gridfs_bucket_new, mongoc_stream_file_new, mongoc_stream_file_get_fd, mongoc_gridfs_bucket_upload_from_stream_with_id, mongoc_stream_close, mongoc_stream_destroy, mongoc_gridfs_bucket_destroy` | 7 |
| grid-removal | `mongoc_client_get_gridfs, mongoc_gridfs_remove_by_filename, mongoc_gridfs_destroy` | 4 |
| grid-status | `mongoc_client_get_gridfs, mongoc_gridfs_find_one_by_filename, mongoc_stream_gridfs_new, mongoc_stream_flush, mongoc_stream_close, mongoc_stream_destroy, mongoc_gridfs_file_get_id, mongoc_gridfs_file_destroy, mongoc_gridfs_destroy` | 4 |
| grid-write | `mongoc_gridfs_bucket_new, mongoc_gridfs_bucket_download_to_stream, mongoc_gridfs_bucket_destroy` | 7 |
| handshake-mechanisms | `mongoc_client_append_metadata, mongoc_client_set_appname, mongoc_database_command_simple, mongoc_apm_callbacks_new, mongoc_apm_set_command_started_cb, mongoc_apm_set_command_succeeded_cb, mongoc_apm_set_command_failed_cb, mongoc_client_set_apm_callbacks, mongoc_apm_callbacks_destroy` | 14 |
| heartbeat-outage | `mongoc_client_pool_new_with_error, mongoc_client_pool_set_error_api, mongoc_client_pool_set_apm_callbacks, mongoc_client_pool_set_structured_log_opts, mongoc_client_pool_pop, mongoc_client_pool_push, mongoc_client_pool_destroy, mongoc_structured_log_get_level_name, mongoc_structured_log_get_component_name, mongoc_structured_log_entry_get_message_string, mongoc_structured_log_entry_message_as_bson, mongoc_structured_log_entry_get_level, mongoc_structured_log_entry_get_component, mongoc_apm_server_heartbeat_failed_get_awaited` | 3 |
| idle-connection | `mongoc_collection_find_with_opts, mongoc_apm_callbacks_new, mongoc_apm_set_server_changed_cb, mongoc_client_set_apm_callbacks, mongoc_apm_callbacks_destroy, mongoc_client_destroy` | 12 |
| implicit-reads | `mongoc_collection_find_with_opts` | 5 |
| index-pages | `mongoc_collection_find_indexes_with_opts` | 4 |
| insert_many | `mongoc_collection_insert_many` | 15 |
| log-redaction | `mongoc_structured_log_opts_new, mongoc_structured_log_opts_set_handler, mongoc_structured_log_opts_set_max_level_for_all_components, mongoc_structured_log_opts_set_max_level_for_component, mongoc_structured_log_opts_get_max_level_for_component, mongoc_structured_log_opts_set_max_document_length, mongoc_structured_log_opts_get_max_document_length, mongoc_client_set_structured_log_opts, mongoc_structured_log_opts_destroy, mongoc_database_command_simple, mongoc_structured_log_get_component_name, mongoc_structured_log_get_level_name, mongoc_structured_log_entry_message_as_bson, mongoc_structured_log_entry_get_component, mongoc_structured_log_entry_get_level, mongoc_structured_log_entry_get_message_string` | 14 |
| metadata | `mongoc_client_append_metadata, mongoc_client_set_appname, mongoc_database_command_simple, mongoc_apm_callbacks_new, mongoc_apm_set_command_started_cb, mongoc_apm_set_command_succeeded_cb, mongoc_apm_set_command_failed_cb, mongoc_client_set_apm_callbacks, mongoc_apm_callbacks_destroy` | 11 |
| retry-clocks | `mongoc_collection_find_with_opts, mongoc_client_start_session, mongoc_client_session_destroy, mongoc_client_destroy` | 38 |
| retry-selection | `mongoc_collection_find_with_opts, mongoc_collection_aggregate, mongoc_collection_insert_one, mongoc_collection_delete_one, mongoc_collection_update_one` | 22 |
| selection-outage | `mongoc_client_pool_new_with_error, mongoc_client_pool_set_error_api, mongoc_client_pool_set_apm_callbacks, mongoc_client_pool_set_structured_log_opts, mongoc_client_pool_pop, mongoc_client_pool_push, mongoc_client_pool_destroy, mongoc_collection_insert_one, mongoc_collection_create_bulk_operation_with_opts, mongoc_bulk_operation_insert_with_opts, mongoc_bulk_operation_execute, mongoc_bulk_operation_destroy, mongoc_bulkwrite_execute, mongoc_structured_log_get_component_name, mongoc_structured_log_get_level_name, mongoc_structured_log_entry_message_as_bson, mongoc_structured_log_entry_get_component, mongoc_structured_log_entry_get_level, mongoc_structured_log_entry_get_message_string` | 4 |
| session-isolation | `mongoc_client_start_session, mongoc_client_session_advance_cluster_time, mongoc_client_session_get_cluster_time, mongoc_collection_find_with_opts, mongoc_client_session_destroy, mongoc_client_destroy` | 6 |
| session-sweep | `mongoc_client_start_session, mongoc_client_command_with_opts, mongoc_client_session_destroy, mongoc_client_destroy` | 5 |
| silent-hints | `mongoc_collection_update_one, mongoc_collection_update_many, mongoc_collection_replace_one, mongoc_collection_delete_one, mongoc_collection_delete_many, mongoc_collection_find_and_modify_with_opts, mongoc_bulk_operation_execute` | 26 |
| stream-fallback | `mongoc_collection_find_with_opts, mongoc_collection_aggregate, mongoc_cursor_next, mongoc_cursor_get_id, mongoc_cursor_more, mongoc_cursor_error_document, mongoc_cursor_destroy, mongoc_collection_watch, mongoc_change_stream_next, mongoc_change_stream_get_resume_token, mongoc_change_stream_error_document, mongoc_change_stream_destroy, mongoc_client_destroy` | 30 |
| visibility | `mongoc_apm_callbacks_new, mongoc_apm_set_command_started_cb, mongoc_apm_set_command_succeeded_cb, mongoc_client_set_apm_callbacks, mongoc_apm_callbacks_destroy, mongoc_database_command_simple` | 9 |
| write-errors | `mongoc_collection_insert_one, mongoc_collection_update_one, mongoc_collection_delete_one, mongoc_bulk_operation_execute, mongoc_client_write_command_with_opts, mongoc_client_start_session, mongoc_client_session_get_lsid, mongoc_client_session_append, mongoc_client_session_destroy` | 9 |

The pinned build installs 52 headers declaring 770 functions. The public include reaches 769 declarations, including transitive headers and expanded GridFS accessors. The separate OpenSSL implementation header is outside this count. Declarations alone do not establish link availability in a particular build.

Each explicitly modeled call counts once, even if the driver rejects it locally or sends multiple commands. Callback getters have separate counts for results checked inside a callback. Incidental adapter calls receive no credit. Use `coverage --details` for each declaration, its source location and counts by profile.

Of the public declarations, 634 have deployment calls, 133 more have only local calls, 0 callable declarations have no check and 2 deprecated names have no symbol in the pinned builds. The driver action verifies both types and linkage.

| Header | Deployment | Local only | Open | Declaration only |
|---|---|---|---|---|
| `mongoc-apm.h` | 79 | 0 | 0 | 0 |
| `mongoc-bulk-operation.h` | 31 | 0 | 0 | 0 |
| `mongoc-bulkwrite.h` | 68 | 0 | 0 | 0 |
| `mongoc-change-stream.h` | 4 | 0 | 0 | 0 |
| `mongoc-client-pool.h` | 16 | 0 | 0 | 0 |
| `mongoc-client-session.h` | 41 | 0 | 0 | 0 |
| `mongoc-client-side-encryption.h` | 68 | 46 | 0 | 0 |
| `mongoc-client.h` | 44 | 1 | 0 | 0 |
| `mongoc-collection.h` | 43 | 0 | 0 | 0 |
| `mongoc-cursor.h` | 18 | 0 | 0 | 2 |
| `mongoc-database.h` | 26 | 0 | 0 | 0 |
| `mongoc-error.h` | 1 | 0 | 0 | 0 |
| `mongoc-find-and-modify.h` | 16 | 0 | 0 | 0 |
| `mongoc-gridfs-bucket.h` | 12 | 0 | 0 | 0 |
| `mongoc-gridfs-file-list.h` | 3 | 0 | 0 | 0 |
| `mongoc-gridfs-file.h` | 23 | 0 | 0 | 0 |
| `mongoc-gridfs.h` | 10 | 0 | 0 | 0 |
| `mongoc-handshake.h` | 0 | 1 | 0 | 0 |
| `mongoc-init.h` | 0 | 2 | 0 | 0 |
| `mongoc-log.h` | 0 | 6 | 0 | 0 |
| `mongoc-oidc-callback.h` | 16 | 0 | 0 | 0 |
| `mongoc-optional.h` | 5 | 0 | 0 | 0 |
| `mongoc-rand.h` | 0 | 3 | 0 | 0 |
| `mongoc-read-concern.h` | 7 | 0 | 0 | 0 |
| `mongoc-read-prefs.h` | 13 | 0 | 0 | 0 |
| `mongoc-server-api.h` | 10 | 0 | 0 | 0 |
| `mongoc-server-description.h` | 9 | 0 | 0 | 0 |
| `mongoc-sleep.h` | 1 | 1 | 0 | 0 |
| `mongoc-socket.h` | 0 | 17 | 0 | 0 |
| `mongoc-ssl.h` | 0 | 1 | 0 | 0 |
| `mongoc-stream-buffered.h` | 1 | 0 | 0 | 0 |
| `mongoc-stream-file.h` | 2 | 1 | 0 | 0 |
| `mongoc-stream-gridfs.h` | 1 | 0 | 0 | 0 |
| `mongoc-stream-socket.h` | 0 | 2 | 0 | 0 |
| `mongoc-stream-tls.h` | 0 | 3 | 0 | 0 |
| `mongoc-stream.h` | 13 | 2 | 0 | 0 |
| `mongoc-structured-log.h` | 14 | 4 | 0 | 0 |
| `mongoc-topology-description.h` | 6 | 0 | 0 | 0 |
| `mongoc-uri.h` | 13 | 38 | 0 | 0 |
| `mongoc-version-functions.h` | 0 | 5 | 0 | 0 |
| `mongoc-write-concern.h` | 20 | 0 | 0 | 0 |
