# MongoDB 8.0 contract coverage

Snapshot `05c62b53c146d28f`. Regenerate with `coverage --matrix`.
These counts describe generated checks. A verdict for an individual target requires a separate run.

Of 161 command pages, 147 have a required successful reply, 0 lack a raw example and 3 were removed.
Rejection cases alone cover 10 pages. Other checks without a required success cover 1.
No command is certified complete.

## Release declarations

MongoDB 8.0.38 supplies 103 direct command declarations, 5 named requests and 1 argument options structure. 49 active pages have no direct IDL binding. The [inventory](inventory/declarations.jsonl) also identifies 9 command aliases, 53 reply bindings, 145 structures, 22 enumerations and 71 types.

Of the command-specific input paths, 347 occur in a raw request requiring a successful command envelope, 42 occur only in other requests and 299 have no example. 56 paths are internal or ignored. 370 paths have no exact name match in the manual option and syntax ledgers. Neither path presence nor a successful envelope proves that the option took effect.

Across generic request paths, 18 have a required success, 0 have other inputs only and 42 are absent. Use `coverage --command NAME` for release fields, provenance, type expressions, counts and a named witness. Generic fields have a separate list in the detailed report.
The command list and IDL differ on Stable API membership for `bulkWrite`.

The pinned manual marks 3 commands as Atlas only, 5 as internal and 9 as deprecated. These notices can overlap removal and coverage status. Each notice links to its source. An unlabeled row still needs a scope review.

## Deployment profiles

Standalone uses defaults. Configured uses explicit startup settings. Log-rename and log-reopen observe distinct private file destinations. TLS-files checks private loopback certificate replacement with no users or data. Certificate-users checks a local X.509 identity and read-only grants. Private-shutdown owns one process and its storage directory. Historical-series disables the TTL worker only for the published historical driver inputs. No-scripting disables server-side JavaScript. Replica uses one voting member. Voters uses three private data-bearing processes and needs persistent storage. Session-store shortens the logical session refresh period. Sampling uses a private replica with shorter sample refresh, write and retention intervals. Router adds a query router and one config shard. Two-shards uses a separate replica set and process for a second shard. Two-routers provides two routing addresses on a single config shard. Two-shard-routers combines two routing addresses and two voting shards. Secure requires TLS and access control. Recovery histories require persistent storage and are included in the totals. Shell calls exercise a published collection method. They receive no raw command, option or C event credit. The 8.0 OP_QUERY handshake exception is counted separately from OP_MSG operations. OP_MSG steps and C events count logical refreshes even when a server pushes a batch. See responseStreams in a target report for actual stream request and reply counts.

| Profile | Histories | With recovery | OP_MSG steps | OP_QUERY handshakes | Shell calls | C calls | Callback getters | Required C events | Optional C events |
|---|---|---|---|---|---|---|---|---|---|
| certificate-users | 12 | 0 | 21 | 0 | 0 | 66 | 0 | 35 | 0 |
| configured | 2 | 1 | 30 | 0 | 0 | 0 | 0 | 0 | 0 |
| historical-series | 1 | 0 | 0 | 0 | 0 | 6 | 0 | 6 | 0 |
| log-rename | 3 | 0 | 6 | 0 | 0 | 1 | 0 | 1 | 0 |
| log-reopen | 2 | 0 | 4 | 0 | 0 | 0 | 0 | 0 | 0 |
| no-scripting | 7 | 0 | 19 | 0 | 0 | 6 | 0 | 6 | 0 |
| private-shutdown | 4 | 1 | 9 | 0 | 0 | 0 | 0 | 0 | 0 |
| replica | 708 | 4 | 2056 | 0 | 9 | 4226 | 765 | 2287 | 20 |
| router | 127 | 0 | 912 | 0 | 0 | 421 | 24 | 196 | 0 |
| sampling | 3 | 0 | 33 | 0 | 0 | 0 | 0 | 0 | 0 |
| secure | 19 | 0 | 30 | 0 | 0 | 210 | 0 | 170 | 0 |
| secure-replica | 25 | 0 | 2 | 0 | 0 | 669 | 0 | 456 | 0 |
| session-store | 10 | 1 | 44 | 0 | 0 | 36 | 0 | 16 | 0 |
| standalone | 1646 | 28 | 5513 | 6 | 1 | 8298 | 3230 | 3898 | 0 |
| tls-files | 4 | 0 | 22 | 0 | 0 | 0 | 0 | 0 | 0 |
| two-routers | 76 | 0 | 68 | 0 | 0 | 925 | 86 | 395 | 0 |
| two-shard-routers | 7 | 0 | 22 | 0 | 0 | 228 | 0 | 102 | 0 |
| two-shards | 235 | 47 | 8201 | 0 | 0 | 776 | 0 | 446 | 0 |
| voters | 18 | 1 | 116 | 0 | 0 | 76 | 158 | 13 | 0 |

### Source questions

Of 117 original questions, 1 have [recorded decisions](reviews.json) and 116 remain open. 0 new questions are open. A decision identifies the applicable rule. Its live result is recorded separately.

- `api.required` has 4 independent public checks alongside `api.missing`. The manual gives InvalidOptions (72) for true flags without apiVersion. The 8.0.38 parameter tests require 4886600. Check the numeric release error, the public error and the absence of effects independently.
- `cache.version` has 6 checks under review. The field definition and prototypes use numbers but the worked 8.0 inventory uses quoted engine identifiers. The numeric predicate did not validate independently. Test it separately while limiting mandatory values to version 1 or 2 in the two documented representations.
- `convert.uuid_default` has 1 check under review. The UUID page calls non-string input an error while specifying shorthand for a conversion that propagates null. Probe the null reading separately and restrict alternatives to this explicit null case.
- `defaults.omission` has 5 checks under review. The getter describes absent fields, while the 8.0 reset example displays the implicit level after removing a global read default. The omission condition did not validate independently. Keep the condition separate from origin and value checks until the distinction is resolved.
- `diagnostic.host_scope` has 1 check under review. The hostInfo page directs the caller to admin without defining enforcement. Mandatory rejection outside admin failed independent 8.0 validation. Preserve the probe pending explicit evidence of server behavior.
- `merge.inert_accept` has 1 check under review. The stage manual lists keepExisting and discard separately without specifying whether this combination is admissible. The independent MongoDB 8.0.38 check did not validate acceptance. Retain the prediction until authoritative documentation defines the pairing.
- `metadata.sparse` has 2 checks under review. The pinned 8.0 command manual excludes sparse but the independent strict creation check did not validate rejection. The separate strict hint rule remains mandatory.
- `oplog.inclusive` has 2 checks under review. The command reference calls 990 MB the minimum and the procedure requires more than 990 MB. Track acceptance separately from the atomic effect.
- `oplog.persist` has 2 checks under review. The command reference says the resized oplog persists absent a retention override. The startup option says to update oplogSize to persist the change, even though it also says this setting does not affect an existing oplog. Check the reference prediction separately.
- `placement.rollback` has 3 checks under review. The original unchanged-index predicate failed the independent 8.0.38 check. The manual requires creation before sharding but leaves ordering against presplit validation and rollback unspecified. Check this hypothesis separately from both catalog transitions.
- `profile.level` has 1 check under review. The manual lists only levels 0, 1 and 2 but does not define the result of requesting level 3. Check the original rejection separately pending clarification. The state must remain unchanged.
- `read_limit.default` has 4 checks under review. Access control is disabled by default. The manual describes unrestricted access without specifying how an unnamed caller receives bypassDefaultMaxTimeMS. Keep the configured limit prediction, which failed independent 8.0.38 validation, separate from authenticated reader and bypass checks.
- `read_limit.wait` has 7 checks under review. The snapshot reference describes a lagging member. It does not establish that a solitary primary must accept an unissued logical time. The original expiration prediction failed independent 8.0.38 validation. Check rejection without data and retain the prediction separately from actual budget enforcement.
- `sampler.ns_example` has 1 check under review. The configuration example uses ns. The stage reference specifies namespace and does not list ns. Keep the example as a separate question pending clarification of alias support.
- `script.scalar_init` has 2 checks under review. The manual binds the named field of a document key. It does not state whether a scalar key exposes the original field name. The extrapolation failed independent validation. Retain both branches of the fixed equality test and require the same choice for both input orders.
- `text.negative_error` has 1 check under review. The negative-start example returns -1 while the behavior section prescribes an error. Check the prose separately and limit the alternative to that exact input.
- `text.trim_characters` has 1 check under review. The 8.0.22 length note specifies characters while its error example uses bytes. Preserve both readings only for the isolated multibyte probe.
- `view.natural` has 1 check under review. The prohibition in the views extract is not included in the published list of view restrictions. Its rejection claim did not validate independently. Retain that predicate pending confirmation of its applicability.
- `view.single_accept` has 1 check under review. The view note guarantees no open cursor. It does not explicitly state the admission conditions for this combination without a limit. The independent acceptance check failed. The driver findOne shape has an explicit limit.
- `window.covariance_single` has 1 check under review. The shared snippet says null for a single document. The population example and the sample page's comparison specify zero. Keep both predictions explicit until the manual resolves the conflict.
- `backup.all` remains mandatory during review. The 8.0 manual explicitly gives $all precedence over currentOp output filters. This did not validate in an independent 8.0.38 check. Preserve the filter override pending authoritative clarification.
- `block.release` remains mandatory during review. The manual calls reason optional, describes a reason conflict only on enable and says global false releases the block. Release without repeating an explicit reason failed the independent 8.0.38 check. Retain the rule pending clarification.
- `calendar.unsigned` remains mandatory during review. The manual uses the ObjectId timestamp and the driver specification explicitly requires unsigned epoch seconds. Independent 8.0.38 validation failed for high-bit ObjectIds in both conversion and extraction. Preserve the unsigned requirement pending version-specific clarification.
- `capacity.depth_excess` remains mandatory during review. The 8.0 manual states a 100-level upper bound and the Extended JSON design cites it independently. Insert and update rejection beyond 100 embedded containers did not validate on 8.0.38. Retain both obligations while distinguishing a published support bound from a guaranteed rejection.
- `capacity.depth_root` remains mandatory during review. The driver visitor example includes the root, while the libbson validator counts nested containers from zero and has its own safety bound. Keep the stricter 101-container rejection under review pending a server-specific definition.
- `capped.exempt` remains mandatory during review. The explicit capped collection exception to notablescan did not validate on an independent 8.0.38 check. Keep the documented filtered read mandatory pending further authoritative evidence.
- `catalog.drop_star_array` remains mandatory during review. The command manual documents a scalar wildcard and rejects an array containing an absent name. MongoDB 8.0.38 accepted both audited lists beginning with an asterisk, so later catalog checks were not reached. Keep the rejection and preservation requirement pending a source for any special treatment of the first array element.
- `chunk.clear_hashed` remains mandatory during review. The manual forbids using find on a hashed key and directs the caller to use bounds. Interpreting this prohibition as mandatory command rejection did not validate independently on 8.0.38. Retain the predicate pending clarification of server enforcement.
- `client.block_release` remains mandatory during review. The manual calls reason optional, describes a reason conflict only on enable and says global false releases the block. Release without repeating an explicit reason failed the independent 8.0.38 check. Retain the rule pending clarification.
- `client.chunk_size` remains mandatory during review. The field definition explicitly requires an integer and the examples use BSON Long. This type failed the independent 8.0.38 check. Retain the integer requirement pending authoritative clarification.
- `client.fusion` remains mandatory during review. The 8.0 reference permits explicitly sorted local input pipelines. Independent 8.0.38 validation encountered a feature gate. Keep the local success requirement pending clarification of deployment availability.
- `client.handoff_repeat` remains mandatory during review. After automatic recovery on a replacement router, the independent source check rejected a later commit with code 251. The driver must retain the latest recovery document, even if empty. Keep success and exactly-once effects mandatory while reviewing repeated recovery on this path.
- `client.id_dotted` remains mandatory during review. The 8.0 field-name restrictions prohibit periods under _id. The C driver's insertOne program explicitly requires success for this input. Keep it isolated pending an authoritative clarification.
- `client.logout_denied` remains mandatory during review. The first specification assumed a successful reply on a repeated anonymous logout. Independent 8.0.38 validation rejected that prediction. The method promises no state change. Apply the general authentication rule after the first account exists, but seek a command-specific source for the response to a repeated logout.
- `client.occupied` remains mandatory during review. The manual specifies generation of missing positions. Independent 8.0.38 validation failed preservation of occupied positions one step after the global minimum. Keep the uniqueness requirement pending clarification.
- `client.oid_unsigned` remains mandatory during review. The C source tests explicitly include the 2038 and 2106 dates. The high-bit calendar conversion did not validate independently on 8.0.38. Keep the aggregate cursor check under the same review as calendar.unsigned.
- `client.pattern_survives` remains mandatory during review. The documented user and role selectors restrict owners. At the first continuation of an unrelated session this rule failed the independent 8.0.38 check. Keep the restriction pending clarification.
- `client.pre_epoch` remains mandatory during review. Signed BSON milliseconds and whole-unit displacement require retaining the subsecond fraction. Independent 8.0.38 validation failed on dates immediately before the epoch. Keep the signed rule pending clarification.
- `client.primary_equal` remains mandatory during review. The published C driver example expects success with stepdown and catch-up periods both 30 seconds. The 8.0 manual requires the first period to be greater. Keep the equality question open regardless of a successful execution. The separate 31 second schedule follows the manual.
- `client.profiling` remains mandatory during review. The 8.0 return fields specify that a note appears only with a previous filter. This requirement failed an independent 8.0.38 check on requests changing the filter. Keep it mandatory.
- `client.quantile_maximum` remains mandatory during review. Approximation allows small variations but a constant sample has no spread. The 8.0.38 source check failed the upper endpoint on a negative constant. Retain the constant-group invariant pending clarification.
- `client.router_map` remains mandatory during review. A config shard gives the same member two roles. The manual requires unique document fields and shows a separate config entry. The strict decoder found a duplicate config key in the independent 8.0.38 check. Keep the singleton maps mandatory pending clarification of this combination.
- `client.session_pattern` remains mandatory during review. The documented UUID-only lsid pattern did not validate on an independent 8.0.38 check. Preserve the explicit syntax pending authoritative clarification.
- `client.single_deviation` remains mandatory during review. The window result-type include specifies double and the single-value paragraph specifies zero. The independent 8.0.38 check failed the double-type requirement for a bounded frame. Preserve the explicit type for review.
- `cluster.single` remains mandatory during review. The setter reference limits a request to one parameter. The two-setting rejection failed independent 8.0.38 validation. Keep it mandatory pending source clarification.
- `cluster.standalone` remains mandatory during review. The 8.0 setter reference explicitly excludes standalone deployments. Rejection did not validate independently on 8.0.38. Keep the restriction and verify deployment identity first.
- `cluster_catalog.balance` remains mandatory during review. The 8.0.10+ field table specifies an integer chunkSize in MiB. The independent 8.0.38 check failed this type requirement. Keep the integer check pending source clarification.
- `clustered.count` remains mandatory during review. The 8.0 manual defines counts as the number of indexes and says every collection has an identifier index. The C suite lists that index for clustered collections. The first secondary build failed independent validation of the initial count. Retain the logical index count and check the catalog separately. Clarify whether the build command has a special accounting convention for indexes stored with the data.
- `convert.binary_identity` remains mandatory during review. The 8.0-specific note states that the original value and subtype are retained. This qualifies the earlier strings-only constraint. The generic-to-UUID probe failed independent 8.0.38 validation. Preserve the versioned rule pending clarification.
- `convert.double_edge` remains mandatory during review. The toInt and convert pages both state that the truncated double must fit in int32. The two boundary fractions and the guarded conversion did not validate independently on 8.0.38. Retain range checks after truncation pending clarification.
- `date.pre_epoch` remains mandatory during review. Signed BSON milliseconds and whole-unit displacement require retaining the subsecond fraction. Independent 8.0.38 validation failed on dates immediately before the epoch. Keep the signed rule pending clarification.
- `dedicated.index_first` remains mandatory during review. The 8.0 manual describes the implication of true but does not disambiguate an implicit create by the router before a shard builds the index. Keep the strict fresh-namespace flag under review, independently of the index catalog.
- `dedicated.mapping` remains mandatory during review. The manual requires unique field names and distinct inverse map entries. Keep the exact host and address dictionaries mandatory. A duplicate host field in the independent dedicated-server check needs review.
- `dedicated.range_size` remains mandatory during review. The integer requirement also applies to the draining status. Keep the width issue from placement.compliant under review independently of the reason for noncompliance.
- `distribution.owners` remains mandatory during review. The first independent 8.0.38 audit could not verify all per-shard fields on variable-width data. Preserve the manual's integer counts and exact uncompressed totals. Check fixed-width inputs separately.
- `explain.output` remains mandatory during review. The explicit 8.0 manual prohibition of execution statistics for a pipeline containing $out did not validate in an independent 8.0.38 check. Keep the documented restriction mandatory pending authoritative clarification.
- `fulltext.aggregation_or` remains mandatory during review. The aggregation restriction explicitly forbids text inside an or. Independent 8.0.38 validation accepted a disjunction with an indexed alternate clause. Keep the aggregation rejection separate from indexed find.
- `fusion.stage` remains mandatory during review. The 8.0 reference permits explicitly sorted local input pipelines. Independent 8.0.38 validation encountered a feature gate. Keep the local success requirement pending clarification of deployment availability.
- `gaps.carry_order` remains mandatory during review. Both the sortBy table and the locf paragraph explicitly require sortBy. The independent 8.0.38 check did not validate rejection of an unordered locf request. Keep the requirement under review.
- `gaps.empty_target` remains mandatory during review. The field instruction is required and specifies two allowed names. Independent 8.0.38 validation did not confirm rejection of an empty object. Preserve the documented requirement for review.
- `gaps.occupied` remains mandatory during review. The manual specifies generation of missing positions. Independent 8.0.38 validation failed preservation of occupied positions one step after the global minimum. Keep the uniqueness requirement pending clarification.
- `geo.exclude_box` remains mandatory during review. The box definition expressly excludes GeoJSON. The mixed-location assertion on 8.0.38 returned an extra result. Retain the documented exclusion pending clarification.
- `geo.exclude_center` remains mandatory during review. The center definition expressly excludes GeoJSON. The mixed-location assertion on 8.0.38 returned an extra result. Retain the documented exclusion pending clarification.
- `geo.exclude_polygon` remains mandatory during review. The polygon definition expressly excludes GeoJSON. The mixed-location assertion on 8.0.38 returned an extra result. Retain the documented exclusion pending clarification.
- `inspect.background` remains mandatory during review. The 8.0 manual describes background validation without specifying a topology restriction. The standalone prediction after a flush failed independent 8.0.38 validation. Keep the requirement in place, test the replica case separately and seek a source that resolves standalone eligibility.
- `jumbo.size` remains mandatory during review. The integer requirement also applies to two-shard status. Review its BSON representation with placement.compliant. Preserve the field definition and the typed examples.
- `locks.report` remains mandatory during review. The lockInfo output example includes convertMode NONE and the table defines the conversion mode. The prediction that every held lock reports it failed independent 8.0.38 validation. Retain the explicit field requirement pending a source on omission for inactive conversions.
- `locks.router` remains mandatory during review. The manual command page and command index both limit lockInfo to mongod. The router rejection prediction failed independent 8.0.38 validation. Retain the scope restriction pending a documented rule for routing this internal diagnostic.
- `log.comment` remains mandatory during review. The manual says the optional message is logged at rotation. The message did not validate independently for the server selector with auditing disabled on 8.0.38. Clarify the destination and timing. Retain the full requirement and exercise both modes separately without a comment.
- `maint.immediate_stop` remains mandatory during review. The manual prescribes a stop before changing configuration and gives no readiness signal following a successful enable. A stop immediately after re-enabling on a restarted 8.0.38 process failed with ObjectIsBusy. Preserve the successful stop requirement independently of the next start.
- `maint.restart` remains mandatory during review. The manual permits restarting after background compaction is disabled. It gives no completion signal or timing guarantee for a successful stop reply. The immediate restart requirement failed in an 8.0.38 recovery check. Keep success mandatory until a documented boundary is available.
- `maint.same` remains mandatory during review. The 8.0 blocking rule covers a call made during active compaction. It gives no exception for an identical continuous configuration. The rejection did not validate independently on 8.0.38. Keep the rule open pending clarification of the meaning of active and the treatment of repeated enable requests.
- `manual.throttle` remains mandatory during review. The moveChunk option table says writeConcern requires _secondaryThrottle true. A distinct recipient did not establish either required rejection with false in the independent 8.0.38 audit. The two enabled cases passed. Keep the explicit dependency while reviewing possible command-level and migration-level concern distinctions.
- `migration.throttle` remains mandatory during review. The 8.0 manual requires enabled throttling for a migration concern. The same-owner rejection failed independent 8.0.38 testing. Validation order for no-op requests is unspecified. Distinct-recipient checks in manual.throttle also require review.
- `numeric.precision` remains mandatory during review. The documented exclusive precision range did not validate in the independent 8.0.38 check. Preserve both excluded endpoints for round and trunc pending authoritative clarification.
- `object.missing_input` remains mandatory during review. The explicit getField missing-input null result in the 8.0 manual did not validate on the independent 8.0.38 check. Preserve the documented rule pending clarification.
- `object.read_type` remains mandatory during review. The explicit getField scalar-input rejection in the 8.0 manual did not validate on the independent 8.0.38 check. Preserve the documented rule pending clarification.
- `owner_index.cleanup` remains mandatory during review. The manual recommends cleanup through the router after a partial build. It does not establish the combined status when a shard lacks the index. The MongoDB 8.0.38 audit returned IndexNotFound in all eight cases. Retain the success requirement and inspect the catalog effects separately without granting credit for a rejected command.
- `owners.wait_balancer` remains mandatory during review. The 8.0 removeShard note requires an enabled balancer even for an empty shard. The independent 8.0.38 check did not stay in the draining state after an explicit stop. Keep the empty-shard barrier mandatory pending clarification of the published rule.
- `placement.compliant` remains mandatory during review. The field definition explicitly requires an integer and the examples use BSON Long. This type failed the independent 8.0.38 check. Retain the integer requirement pending authoritative clarification.
- `profile.note` remains mandatory during review. The 8.0 return fields specify that a note appears only with a previous filter. This requirement failed an independent 8.0.38 check on requests changing the filter. Keep it mandatory.
- `quantile.maximum` remains mandatory during review. Approximation allows small variations but a constant sample has no spread. The 8.0.38 source check failed the upper endpoint on a negative constant. Retain the constant-group invariant pending clarification.
- `reshape.collation` remains mandatory during review. Both the command reference and shell method explicitly require failure if the collection has a default collation and the request omits simple collation. That rule failed independent 8.0.38 validation. Retain rejection pending a documentary resolution.
- `reshape.zone` remains mandatory during review. The definition and zone procedure require removing associations first. The considerations also describe automatic zone removal. Keep the prerequisite and require rejection pending clarification of enforcement.
- `route.map` remains mandatory during review. A config shard gives the same member two roles. The manual requires unique document fields and shows a separate config entry. The strict decoder found a duplicate config key in the independent 8.0.38 check. Keep the singleton maps mandatory pending clarification of this combination.
- `route.recovered_count` remains mandatory during review. One independent 8.0.38 run observed a new singleShard initiation during a recovery after restart. The same frozen schedule also passed. Keep per-router attribution and all category checks mandatory while investigating isolation of router-wide counters.
- `sample.fraction` remains mandatory during review. The size must be an integer according to the 8.0 manual. The independent 8.0.38 check did not reject 1.5. Keep the integer requirement pending clarification.
- `sample.zero` remains mandatory during review. The 8.0 manual sets the minimum size at one. The 8.0.38 validation did not reject zero. Enforce the published lower bound while seeking clarification.
- `sampler.ignored` remains mandatory during review. The command field table says to ignore samplesPerSecond when disabling sampling. Independent 8.0.38 validation rejected this combination. Retain the documented behavior pending clarification.
- `selection.empty` remains mandatory during review. The 8.0 manual explicitly specifies null for first and last on empty arrays. The independent 8.0.38 check failed this assertion. Retain the documented requirement pending clarification.
- `session.pattern` remains mandatory during review. The documented UUID-only lsid pattern did not validate on an independent 8.0.38 check. Preserve the explicit syntax pending authoritative clarification.
- `text.legacy_start` remains mandatory during review. The deprecated alias explicitly specifies a negative start while the byte operator requires a nonnegative index. Independent 8.0.38 validation failed the combined legacy projection. Keep the ASCII requirement and evaluate it separately.
- `text.replace_pattern` remains mandatory during review. The pinned 8.0 page explicitly permits a regex and gives a whole-word example. Its independent validation failed on 8.0.38. Retain this narrower requirement pending version-specific clarification.
- `text.split_null` remains mandatory during review. The behavior section explicitly requires an error for non-string inputs. Neither explicit null probe validated independently on 8.0.38. Preserve both assertions while reviewing whether the constraint has a null exception.
- `text.substring_type` remains mandatory during review. The included text for both operators explicitly prescribes errors. The numeric-input rejection did not validate independently on 8.0.38. Retain rejection while reviewing the scope of scalar conversions.
- `txn.catalog_automatic` remains mandatory during review. The command page ties true to a collection created as part of this index command. The independent check did not validate that reading after an explicit create earlier in the transaction. Keep the field constraint distinct from index eligibility and atomicity.
- `txn.catalog_recreate` remains mandatory during review. The 8.0 create reference prescribes success with identical options. The single-participant transaction check did not validate that result. The transaction page explicitly discusses repeated index definitions and does not resolve repeated plain create. Retain the documented success as a mandatory question.
- `voter.sync_status` remains mandatory during review. Source selection can be re-evaluated on oplog fetch and the documented override can expire on disconnect. A separate 8.0.38 run did not establish the requested source within 30 seconds after a replicated write. The status check cannot establish continuity of the internal sync connection. Keep both convergence checks mandatory.
- `window.single_deviation` remains mandatory during review. The window result-type include specifies double and the single-value paragraph specifies zero. The independent 8.0.38 check failed the double-type requirement for a bounded frame. Preserve the explicit type for review.

### Wire rules

| Rule | certificate-users | configured | historical-series | log-rename | log-reopen | no-scripting | private-shutdown | replica | router | sampling | secure | secure-replica | session-store | standalone | tls-files | two-routers | two-shard-routers | two-shards | voters |
|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|
| `wire.balance_probe` | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 1 | 0 | 0 | 0 | 0 | 1 | 0 | 0 | 0 | 0 | 0 |
| `wire.batch_size` | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 2 | 0 | 0 | 0 | 0 | 0 |
| `wire.body` | 21 | 30 | 0 | 6 | 4 | 19 | 9 | 2056 | 912 | 33 | 30 | 2 | 44 | 5513 | 22 | 68 | 22 | 8201 | 116 |
| `wire.bson` | 0 | 3 | 0 | 0 | 0 | 14 | 2 | 605 | 180 | 4 | 0 | 0 | 4 | 2410 | 0 | 22 | 0 | 1162 | 0 |
| `wire.bson_native` | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 100 | 0 | 0 | 0 | 0 | 0 |
| `wire.checksum` | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 5 | 5 | 0 | 0 | 0 | 0 | 16 | 0 | 0 | 0 | 0 | 0 |
| `wire.decimal` | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 8 | 0 | 0 | 0 | 0 | 0 |
| `wire.envelope` | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 54 | 0 | 0 | 0 | 0 | 0 |
| `wire.exhaust` | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 13 | 13 | 0 | 0 | 0 | 0 | 13 | 0 | 0 | 0 | 0 | 0 |
| `wire.frame` | 21 | 30 | 0 | 6 | 4 | 19 | 6 | 2056 | 912 | 33 | 30 | 2 | 44 | 5513 | 22 | 68 | 22 | 8183 | 116 |
| `wire.legacy_role` | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 6 | 0 | 0 | 0 | 0 | 0 |
| `wire.legacy_tags` | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 108 | 0 | 0 | 0 | 0 | 0 |
| `wire.negotiate` | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 10 | 0 | 0 | 0 | 0 | 0 |
| `wire.optional` | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 1 | 0 | 0 | 0 | 0 | 0 |
| `wire.query_hello` | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 6 | 0 | 0 | 0 | 0 | 0 |
| `wire.query_reply` | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 6 | 0 | 0 | 0 | 0 | 0 |
| `wire.regex` | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 13 | 0 | 0 | 0 | 0 | 0 |
| `wire.reply_codec` | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 54 | 0 | 0 | 0 | 0 | 0 |
| `wire.secure_init` | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 2 | 0 | 0 | 0 | 0 | 0 | 0 | 0 |
| `wire.sequence` | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 30 | 2 | 0 | 0 | 0 | 0 | 403 | 0 | 0 | 0 | 31 | 0 |
| `wire.silence` | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 18 | 0 | 0 | 0 | 0 | 0 |
| `wire.tls` | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 17 | 1 | 0 | 0 | 16 | 0 | 0 | 0 | 0 |

## Command obligations

The profile columns count raw requests. **OK** and **Error** count required command outcomes. A successful command can include individual write errors. Silent writes, interrupted commits, clean exits and variable outcomes appear only in the profile counts. **C events** counts required command-started events separately.

**Options** counts supplied paths over candidate request options in recognized tables. A dash means no such rows were extracted. See `coverage --command NAME` for source positions and open paths. The categories come from the manual index.

Requests supply 92 of 92 argument rows and 461 of 461 option paths. 553 rows have type checks. 44 pages have no recognized field table. A supplied option may have only rejection cases.

The `analyzeShardKey` shell helper describes `shardKey`, `keyCharacteristics`, `readWriteDistribution`, `sampleRate`, `sampleSize`. The model schedules 10 shell calls. These parameters remain separate from raw command option coverage.

### Inputs outside field tables

Of the pages without a field table, 38 have a reviewed request template and 3 lack one. The remaining 3 were removed. Separate syntax checks cover 104 of 104 selected paths. Missing inputs account for 0 paths. Unresolved source readings account for 0. The counts include each command argument. Nested fields count separately. A matching input establishes its form only.

- `applyOps` remains outside this ledger (internal, no entry grammar).
- `authenticate` remains outside this ledger (authentication helper).
- `whatsmyuri` remains outside this ledger (no input template).

### Administration Commands

| Command | Status | certificate-users | configured | historical-series | log-rename | log-reopen | no-scripting | private-shutdown | replica | router | sampling | secure | secure-replica | session-store | standalone | tls-files | two-routers | two-shard-routers | two-shards | voters | OK | Error | C events | Options |
|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|
| `autoCompact` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 1 | 0 | 0 | 0 | 0 | 15 | 0 | 0 | 0 | 0 | 0 | 12 | 4 | 8 | 2/2 |
| `cloneCollectionAsCapped` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 2 | 0 | 0 | 0 | 0 | 0 | 1 | 1 | 0 | 4/4 |
| `collMod` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 13 | 3 | 0 | 0 | 0 | 0 | 70 | 0 | 0 | 0 | 0 | 0 | 58 | 28 | 49 | — |
| `compact` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 3 | 2 | 0 | 0 | 0 | 0 | 4 | 0 | 0 | 0 | 0 | 0 | 5 | 4 | 7 | 4/4 |
| `compactStructuredEncryptionData` | rejection only | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 1 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 1 | 1 | 1/1 |
| `convertToCapped` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 1 | 0 | 0 | 0 | 0 | 0 | 1 | 0 | 0 | 3/3 |
| `create` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 53 | 68 | 4 | 0 | 0 | 0 | 137 | 0 | 0 | 0 | 9 | 0 | 234 | 37 | 340 | 22/22 |
| `createIndexes` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 73 | 36 | 0 | 0 | 0 | 0 | 193 | 0 | 0 | 0 | 97 | 2 | 355 | 45 | 219 | 24/24 |
| `currentOp` | partial, [deprecated 6.2](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/currentOp.txt#L21) | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 11 | 0 | 0 | 0 | 0 | 0 | 10 | 1 | 0 | 4/4 |
| `drop` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 11 | 0 | 0 | 0 | 0 | 0 | 7 | 0 | 0 | 0 | 8 | 0 | 26 | 0 | 32 | 2/2 |
| `dropConnections` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 3 | 0 | 0 | 0 | 0 | 0 | 3 | 0 | 0 | 0 | 0 | 0 | 2 | 4 | 3 | 2/2 |
| `dropDatabase` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 2 | 0 | 0 | 0 | 0 | 0 | 2 | 0 | 0 | 0 | 0 | 0 | 4 | 0 | 4 | 2/2 |
| `dropIndexes` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 4 | 18 | 0 | 0 | 0 | 0 | 29 | 0 | 0 | 0 | 22 | 0 | 49 | 24 | 24 | 3/3 |
| `filemd5` | partial, [deprecated](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/filemd5.txt#L18) | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 28 | 0 | 0 | 0 | 0 | 0 | 28 | 0 | 14 | — |
| `fsync` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 5 | 0 | 0 | 0 | 0 | 1 | 32 | 0 | 0 | 0 | 113 | 0 | 151 | 0 | 8 | 3/3 |
| `fsyncUnlock` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 9 | 0 | 0 | 0 | 0 | 0 | 9 | 0 | 2 | — |
| `getAuditConfig` | rejection only, [deprecated 7.1](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/includes/deprecated-get-set-auditconfig.rst#L1) | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 2 | 0 | 0 | 0 | 0 | 0 | 0 | 2 | 0 | — |
| `getClusterParameter` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 35 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 34 | 1 | 10 | — |
| `getDefaultRWConcern` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 27 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 27 | 0 | 3 | 2/2 |
| `getParameter` | partial | 0 | 20 | 0 | 0 | 0 | 0 | 0 | 7 | 1 | 0 | 0 | 0 | 0 | 48 | 0 | 1 | 1 | 35 | 0 | 112 | 1 | 7 | 2/2 |
| `killCursors` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 39 | 0 | 0 | 0 | 0 | 0 | 5 | 0 | 0 | 0 | 0 | 0 | 44 | 0 | 77 | 2/2 |
| `killOp` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 2 | 0 | 0 | 0 | 0 | 0 | 1 | 1 | 0 | 2/2 |
| `listCollections` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 117 | 8 | 2 | 0 | 0 | 0 | 172 | 0 | 0 | 0 | 294 | 0 | 592 | 1 | 85 | 4/4 |
| `listDatabases` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 1 | 4 | 0 | 0 | 0 | 0 | 5 | 0 | 0 | 0 | 0 | 0 | 10 | 0 | 29 | 4/4 |
| `listIndexes` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 66 | 73 | 0 | 0 | 0 | 0 | 180 | 0 | 0 | 0 | 454 | 4 | 776 | 1 | 235 | 2/2 |
| `logRotate` | partial | 0 | 0 | 0 | 4 | 2 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 4 | 2 | 1 | 1/1 |
| `reIndex` | partial, [deprecated 6.0](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/reIndex.txt#L21) | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 1 | 1 | 0 | 0 | 0 | 0 | 2 | 0 | 0 | 0 | 0 | 0 | 2 | 2 | 5 | — |
| `removeQuerySettings` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 8 | 0 | 0 | 0 | 0 | 0 | 1 | 0 | 0 | 0 | 0 | 0 | 8 | 1 | 1 | — |
| `renameCollection` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 4 | 0 | 0 | 0 | 0 | 0 | 14 | 0 | 0 | 0 | 0 | 0 | 8 | 10 | 10 | 4/4 |
| `rotateCertificates` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 6 | 0 | 0 | 0 | 0 | 4 | 2 | 2 | 1/1 |
| `setAuditConfig` | rejection only, [deprecated 7.1](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/includes/deprecated-get-set-auditconfig.rst#L1) | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 1 | 0 | 0 | 0 | 0 | 0 | 0 | 1 | 0 | 2/2 |
| `setClusterParameter` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 44 | 0 | 0 | 0 | 0 | 0 | 2 | 0 | 0 | 0 | 0 | 0 | 41 | 5 | 12 | — |
| `setDefaultRWConcern` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 14 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 9 | 5 | 2 | 4/4 |
| `setFeatureCompatibilityVersion` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 3 | 0 | 0 | 0 | 0 | 0 | 5 | 0 | 0 | 0 | 0 | 0 | 4 | 4 | 3 | — |
| `setIndexCommitQuorum` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 7 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 4 | 2 | 9 | 1 | 3/3 |
| `setParameter` | partial | 0 | 6 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 20 | 0 | 0 | 0 | 12 | 0 | 34 | 4 | 0 | — |
| `setQuerySettings` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 10 | 0 | 0 | 0 | 0 | 0 | 1 | 0 | 0 | 0 | 0 | 0 | 9 | 2 | 1 | 7/7 |
| `setUserWriteBlockMode` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 19 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 16 | 3 | 15 | 2/2 |
| `shutdown` | no required success | 0 | 0 | 0 | 0 | 0 | 0 | 4 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 1 | 1 | 3/3 |

### Aggregation Commands

| Command | Status | certificate-users | configured | historical-series | log-rename | log-reopen | no-scripting | private-shutdown | replica | router | sampling | secure | secure-replica | session-store | standalone | tls-files | two-routers | two-shard-routers | two-shards | voters | OK | Error | C events | Options |
|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|
| `aggregate` | partial | 0 | 0 | 0 | 0 | 0 | 2 | 0 | 127 | 80 | 11 | 0 | 0 | 14 | 885 | 0 | 0 | 0 | 128 | 0 | 860 | 381 | 546 | 12/12 |
| `count` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 4 | 0 | 0 | 0 | 0 | 0 | 20 | 0 | 0 | 0 | 41 | 0 | 63 | 1 | 23 | 8/8 |
| `distinct` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 20 | 0 | 0 | 0 | 0 | 0 | 22 | 0 | 0 | 0 | 15 | 0 | 52 | 4 | 33 | 7/7 |
| `mapReduce` | partial, [deprecated 5.0](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/includes/fact-use-aggregation-not-map-reduce.rst#L1) | 0 | 0 | 0 | 0 | 0 | 2 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 20 | 0 | 0 | 0 | 0 | 0 | 12 | 10 | 7 | 15/15 |

### Atlas Search

| Command | Status | certificate-users | configured | historical-series | log-rename | log-reopen | no-scripting | private-shutdown | replica | router | sampling | secure | secure-replica | session-store | standalone | tls-files | two-routers | two-shard-routers | two-shards | voters | OK | Error | C events | Options |
|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|
| `createSearchIndexes` | rejection only, [Atlas only](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/includes/atlas-search-commands/atlas-only-db-command.rst#L3) | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 7 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 7 | 7 | 12/12 |
| `dropSearchIndex` | rejection only, [Atlas only](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/includes/atlas-search-commands/atlas-only-db-command.rst#L3) | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 4 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 4 | 4 | 2/2 |
| `updateSearchIndex` | rejection only, [Atlas only](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/includes/atlas-search-commands/atlas-only-db-command.rst#L3) | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 6 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 6 | 6 | 11/11 |

### Auditing Commands

| Command | Status | certificate-users | configured | historical-series | log-rename | log-reopen | no-scripting | private-shutdown | replica | router | sampling | secure | secure-replica | session-store | standalone | tls-files | two-routers | two-shard-routers | two-shards | voters | OK | Error | C events | Options |
|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|
| `logApplicationMessage` | rejection only | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 1 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 1 | 1 | — |

### Authentication Commands

| Command | Status | certificate-users | configured | historical-series | log-rename | log-reopen | no-scripting | private-shutdown | replica | router | sampling | secure | secure-replica | session-store | standalone | tls-files | two-routers | two-shard-routers | two-shards | voters | OK | Error | C events | Options |
|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|
| `authenticate` | partial | 3 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 2 | 1 | 0 | — |
| `logout` | partial, [deprecated 5.0](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/logout.txt#L21) | 2 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 1 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 3 | 0 | 2 | — |

### Diagnostic Commands

| Command | Status | certificate-users | configured | historical-series | log-rename | log-reopen | no-scripting | private-shutdown | replica | router | sampling | secure | secure-replica | session-store | standalone | tls-files | two-routers | two-shard-routers | two-shards | voters | OK | Error | C events | Options |
|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|
| `buildInfo` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 1 | 0 | 0 | 0 | 0 | 0 | 1 | 0 | 1 | — |
| `collStats` | partial, [deprecated 6.2](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/collStats.txt#L22) | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 16 | 0 | 0 | 0 | 0 | 0 | 30 | 0 | 0 | 0 | 0 | 0 | 46 | 0 | 0 | 1/1 |
| `connPoolStats` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 1 | 0 | 0 | 0 | 0 | 0 | 1 | 0 | 1 | — |
| `connectionStatus` | partial | 8 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 2 | 0 | 0 | 4 | 0 | 0 | 0 | 0 | 0 | 14 | 0 | 150 | 1/1 |
| `dataSize` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 8 | 0 | 0 | 0 | 0 | 0 | 6 | 2 | 0 | 4/4 |
| `dbHash` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 7 | 0 | 0 | 0 | 0 | 0 | 7 | 0 | 0 | 2/2 |
| `dbStats` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 4 | 0 | 0 | 0 | 0 | 0 | 4 | 0 | 0 | 2/2 |
| `explain` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 3 | 0 | 0 | 0 | 0 | 0 | 67 | 0 | 0 | 0 | 0 | 0 | 66 | 4 | 6 | 2/2 |
| `getCmdLineOpts` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 1 | 0 | 0 | 0 | 0 | 0 | 1 | 0 | 1 | — |
| `getLog` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 8 | 0 | 0 | 0 | 0 | 0 | 7 | 1 | 0 | — |
| `hostInfo` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 3 | 0 | 0 | 0 | 0 | 0 | 2 | 0 | 1 | — |
| `listCommands` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 1 | 0 | 0 | 0 | 0 | 0 | 1 | 0 | 1 | — |
| `lockInfo` | partial, [internal](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/lockInfo.txt#L22) | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 1 | 0 | 0 | 0 | 0 | 3 | 0 | 0 | 0 | 0 | 0 | 3 | 1 | 1 | — |
| `ping` | partial | 0 | 0 | 0 | 2 | 2 | 0 | 3 | 2 | 2 | 0 | 0 | 0 | 0 | 33 | 0 | 0 | 0 | 0 | 0 | 36 | 8 | 67 | — |
| `profile` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 12 | 0 | 0 | 0 | 0 | 0 | 32 | 0 | 0 | 0 | 0 | 0 | 41 | 2 | 15 | 3/3 |
| `serverStatus` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 23 | 0 | 0 | 0 | 0 | 0 | 7 | 0 | 16 | 0 | 118 | 0 | 164 | 0 | 8 | — |
| `shardConnPoolStats` | removed in 5.0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | — |
| `top` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 7 | 0 | 0 | 0 | 0 | 0 | 7 | 0 | 0 | — |
| `validate` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 3 | 0 | 0 | 0 | 0 | 0 | 12 | 0 | 0 | 0 | 0 | 0 | 9 | 6 | 2 | 5/5 |
| `validateDBMetadata` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 11 | 0 | 0 | 0 | 0 | 0 | 11 | 0 | 2 | 3/3 |
| `whatsmyuri` | partial, [internal](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/whatsmyuri.txt#L18) | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 1 | 0 | 0 | 0 | 0 | 0 | 1 | 0 | 1 | — |

### Outside the command index

| Command | Status | certificate-users | configured | historical-series | log-rename | log-reopen | no-scripting | private-shutdown | replica | router | sampling | secure | secure-replica | session-store | standalone | tls-files | two-routers | two-shard-routers | two-shards | voters | OK | Error | C events | Options |
|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|
| `getLastError` | removed in 5.1 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | — |
| `getMore` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 155 | 16 | 0 | 0 | 0 | 3 | 83 | 0 | 0 | 0 | 88 | 0 | 298 | 43 | 371 | 4/4 |

### Query Plan Cache Commands

| Command | Status | certificate-users | configured | historical-series | log-rename | log-reopen | no-scripting | private-shutdown | replica | router | sampling | secure | secure-replica | session-store | standalone | tls-files | two-routers | two-shard-routers | two-shards | voters | OK | Error | C events | Options |
|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|
| `planCacheClear` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 9 | 0 | 0 | 0 | 0 | 0 | 9 | 0 | 2 | 5/5 |
| `planCacheClearFilters` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 9 | 0 | 0 | 0 | 0 | 0 | 9 | 0 | 2 | 5/5 |
| `planCacheListFilters` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 24 | 0 | 0 | 0 | 0 | 0 | 24 | 0 | 8 | 1/1 |
| `planCacheSetFilter` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 15 | 0 | 0 | 0 | 0 | 0 | 15 | 0 | 4 | 6/6 |

### Query and Write Operation Commands

| Command | Status | certificate-users | configured | historical-series | log-rename | log-reopen | no-scripting | private-shutdown | replica | router | sampling | secure | secure-replica | session-store | standalone | tls-files | two-routers | two-shard-routers | two-shards | voters | OK | Error | C events | Options |
|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|
| `bulkWrite` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 1 | 0 | 0 | 2 | 0 | 0 | 26 | 0 | 0 | 0 | 0 | 0 | 25 | 4 | 95 | 21/21 |
| `delete` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 22 | 5 | 0 | 0 | 0 | 0 | 76 | 0 | 0 | 0 | 18 | 0 | 118 | 0 | 200 | 10/10 |
| `find` | partial | 6 | 3 | 0 | 0 | 0 | 8 | 1 | 374 | 96 | 2 | 0 | 0 | 6 | 1650 | 0 | 14 | 0 | 3967 | 45 | 6066 | 103 | 2101 | 22/22 |
| `findAndModify` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 16 | 0 | 0 | 0 | 0 | 0 | 40 | 0 | 0 | 0 | 15 | 0 | 55 | 16 | 141 | 15/15 |
| `insert` | partial | 2 | 1 | 0 | 0 | 0 | 7 | 1 | 263 | 101 | 2 | 0 | 0 | 1 | 974 | 0 | 8 | 0 | 350 | 18 | 1699 | 11 | 1795 | 6/6 |
| `update` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 52 | 6 | 1 | 0 | 0 | 0 | 209 | 0 | 4 | 0 | 423 | 0 | 685 | 2 | 460 | 16/16 |

### Replication Commands

| Command | Status | certificate-users | configured | historical-series | log-rename | log-reopen | no-scripting | private-shutdown | replica | router | sampling | secure | secure-replica | session-store | standalone | tls-files | two-routers | two-shard-routers | two-shards | voters | OK | Error | C events | Options |
|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|
| `appendOplogNote` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 3 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 2 | 1 | 1 | 1/1 |
| `applyOps` | rejection only, [internal](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/applyOps.txt#L22) | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 1 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 1 | 1 | — |
| `hello` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 27 | 21 | 4 | 17 | 1 | 2 | 42 | 16 | 3 | 5 | 266 | 11 | 409 | 6 | 78 | — |
| `replSetAbortPrimaryCatchUp` | rejection only | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 3 | 0 | 3 | 0 | — |
| `replSetFreeze` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 3 | 2 | 1 | 0 | — |
| `replSetGetConfig` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 13 | 1 | 1 | 0 | 0 | 1 | 0 | 0 | 1 | 2 | 2 | 1 | 22 | 0 | 2 | 2/2 |
| `replSetGetStatus` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 9 | 0 | 1 | 0 | 0 | 1 | 0 | 0 | 0 | 0 | 0 | 15 | 26 | 0 | 1 | — |
| `replSetInitiate` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 1 | 1 | 1 | 0 | 1 | 1 | 0 | 0 | 1 | 2 | 2 | 1 | 11 | 0 | 0 | — |
| `replSetMaintenance` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 2 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 5 | 4 | 3 | 0 | — |
| `replSetReconfig` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 4 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 2 | 2 | 0 | 2/2 |
| `replSetResizeOplog` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 11 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 7 | 3 | 1 | 2/2 |
| `replSetStepDown` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 1 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 1 | 1 | 1 | 0 | 2/2 |
| `replSetSyncFrom` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 1 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 3 | 1 | 3 | 0 | — |

### Role Management Commands

| Command | Status | certificate-users | configured | historical-series | log-rename | log-reopen | no-scripting | private-shutdown | replica | router | sampling | secure | secure-replica | session-store | standalone | tls-files | two-routers | two-shard-routers | two-shards | voters | OK | Error | C events | Options |
|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|
| `createRole` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 17 | 0 | 0 | 0 | 0 | 0 | 13 | 4 | 78 | 7/7 |
| `dropAllRolesFromDatabase` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 5 | 0 | 0 | 0 | 0 | 0 | 5 | 0 | 1 | 2/2 |
| `dropRole` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 4 | 0 | 0 | 0 | 0 | 0 | 4 | 0 | 0 | 2/2 |
| `grantPrivilegesToRole` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 2 | 0 | 0 | 0 | 0 | 0 | 2 | 0 | 0 | 3/3 |
| `grantRolesToRole` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 1 | 0 | 0 | 0 | 0 | 0 | 1 | 0 | 1 | 3/3 |
| `invalidateUserCache` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 1 | 0 | 0 | 0 | 0 | 0 | 1 | 0 | 0 | — |
| `revokePrivilegesFromRole` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 4 | 0 | 0 | 0 | 0 | 0 | 4 | 0 | 0 | 3/3 |
| `revokeRolesFromRole` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 1 | 0 | 0 | 0 | 0 | 0 | 1 | 0 | 1 | 3/3 |
| `rolesInfo` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 34 | 0 | 0 | 0 | 0 | 0 | 34 | 0 | 6 | 4/4 |
| `updateRole` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 7 | 0 | 0 | 0 | 0 | 0 | 6 | 1 | 2 | 7/7 |

### Session Commands

| Command | Status | certificate-users | configured | historical-series | log-rename | log-reopen | no-scripting | private-shutdown | replica | router | sampling | secure | secure-replica | session-store | standalone | tls-files | two-routers | two-shard-routers | two-shards | voters | OK | Error | C events | Options |
|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|
| `abortTransaction` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 31 | 2 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 10 | 0 | 30 | 0 | 94 | — |
| `commitTransaction` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 34 | 2 | 0 | 0 | 0 | 0 | 0 | 0 | 8 | 0 | 62 | 0 | 86 | 2 | 106 | — |
| `endSessions` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 85 | 4 | 0 | 0 | 0 | 4 | 0 | 0 | 4 | 0 | 48 | 0 | 145 | 0 | 4 | — |
| `killAllSessions` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 1 | 0 | 0 | 1 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 1 | 1 | 2 | — |
| `killAllSessionsByPattern` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 2 | 0 | 0 | 2 | 0 | 1 | 0 | 0 | 0 | 0 | 0 | 0 | 3 | 2 | 12 | — |
| `killSessions` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 2 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 2 | 0 | 0 | — |
| `refreshSessions` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 2 | 0 | 0 | 0 | 0 | 3 | 0 | 0 | 0 | 0 | 0 | 0 | 5 | 0 | 0 | — |
| `startSession` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 100 | 4 | 0 | 0 | 0 | 6 | 0 | 0 | 4 | 0 | 66 | 0 | 180 | 0 | 0 | — |

### Sharding Commands

| Command | Status | certificate-users | configured | historical-series | log-rename | log-reopen | no-scripting | private-shutdown | replica | router | sampling | secure | secure-replica | session-store | standalone | tls-files | two-routers | two-shard-routers | two-shards | voters | OK | Error | C events | Options |
|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|
| `abortMoveCollection` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 1 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 1 | 0 | 1 | 1 | 0 | — |
| `abortReshardCollection` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 2 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 2 | 0 | 0 | — |
| `abortUnshardCollection` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 2 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 1 | 1 | 0 | — |
| `addShard` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 2 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 2 | 2 | 0 | 2 | 4 | 0 | 1/1 |
| `addShardToZone` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 7 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 6 | 1 | 2 | 1/1 |
| `analyzeShardKey` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 21 | 0 | 0 | 0 | 0 | 0 | 1 | 0 | 0 | 0 | 0 | 0 | 7 | 15 | 1 | — |
| `balancerCollectionStatus` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 7 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 5 | 0 | 12 | 0 | 5 | — |
| `balancerStart` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 18 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 37 | 0 | 54 | 1 | 2 | 1/1 |
| `balancerStatus` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 5 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 37 | 0 | 41 | 1 | 0 | — |
| `balancerStop` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 23 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 141 | 0 | 163 | 1 | 17 | 1/1 |
| `checkMetadataConsistency` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 4 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 99 | 0 | 103 | 0 | 1 | 4/4 |
| `cleanupOrphaned` | partial, [deprecated 8.0](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/cleanupOrphaned.txt#L27) | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 5 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 4 | 0 | 7 | 2 | 0 | — |
| `cleanupReshardCollection` | rejection only | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 1 | 0 | 1 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 2 | 1 | — |
| `clearJumboFlag` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 3 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 14 | 0 | 7 | 10 | 0 | 2/2 |
| `commitReshardCollection` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 1 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 1 | 0 | 0 | — |
| `configureCollectionBalancing` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 8 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 28 | 0 | 36 | 0 | 4 | 4/4 |
| `configureQueryAnalyzer` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 27 | 4 | 4 | 0 | 0 | 0 | 1 | 0 | 0 | 0 | 0 | 0 | 30 | 6 | 9 | 2/2 |
| `enableSharding` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 4 | 0 | 0 | 0 | 0 | 1 | 0 | 0 | 0 | 257 | 0 | 253 | 9 | 64 | 1/1 |
| `flushRouterConfig` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 6 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 6 | 0 | 3 | — |
| `getShardMap` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 2 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 1 | 0 | 2 | 1 | 1 | — |
| `isdbgrid` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 1 | 0 | 0 | 0 | 0 | 1 | 0 | 0 | 0 | 0 | 0 | 1 | 1 | 1 | — |
| `listShards` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 38 | 0 | 0 | 0 | 0 | 1 | 0 | 3 | 6 | 122 | 0 | 168 | 2 | 8 | — |
| `mergeAllChunksOnShard` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 2 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 2 | 0 | 0 | 2/2 |
| `mergeChunks` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 17 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 11 | 6 | 2 | 1/1 |
| `moveChunk` | partial, [internal](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/moveChunk.txt#L21) | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 8 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 189 | 0 | 107 | 90 | 13 | 7/7 |
| `moveCollection` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 2 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 5 | 0 | 4 | 3 | 1 | 1/1 |
| `movePrimary` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 1 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 30 | 0 | 30 | 1 | 1 | — |
| `moveRange` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 7 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 19 | 0 | 18 | 8 | 1 | 6/6 |
| `refineCollectionShardKey` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 11 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 6 | 5 | 1 | 1/1 |
| `removeShard` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 1 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 6 | 0 | 6 | 1 | 0 | — |
| `removeShardFromZone` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 9 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 5 | 4 | 2 | 1/1 |
| `reshardCollection` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 6 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 2 | 4 | 0 | 7/7 |
| `setAllowMigrations` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 4 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 20 | 0 | 24 | 0 | 2 | 1/1 |
| `shardCollection` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 74 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 126 | 0 | 187 | 13 | 27 | 8/8 |
| `shardingState` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 2 | 0 | 0 | 0 | 0 | 2 | 0 | 0 | 3 | 57 | 0 | 63 | 1 | 0 | — |
| `split` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 41 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 224 | 0 | 259 | 6 | 33 | 3/3 |
| `transitionFromDedicatedConfigServer` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 1 | 0 | 0 | 0 | 0 | 0 | 0 | 1 | 1 | 16 | 0 | 19 | 0 | 0 | — |
| `transitionToDedicatedConfigServer` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 2 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 98 | 0 | 98 | 1 | 0 | — |
| `unsetSharding` | removed in 5.0, [internal](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/unsetSharding.txt#L20) | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | — |
| `unshardCollection` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 6 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 1 | 5 | 1 | 1/1 |
| `updateZoneKeyRange` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 17 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 10 | 5 | 6 | 3/3 |

### User Management Commands

| Command | Status | certificate-users | configured | historical-series | log-rename | log-reopen | no-scripting | private-shutdown | replica | router | sampling | secure | secure-replica | session-store | standalone | tls-files | two-routers | two-shard-routers | two-shards | voters | OK | Error | C events | Options |
|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|
| `createUser` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 1 | 0 | 0 | 13 | 0 | 0 | 0 | 0 | 0 | 13 | 1 | 131 | 11/11 |
| `dropAllUsersFromDatabase` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 6 | 0 | 0 | 0 | 0 | 0 | 6 | 0 | 2 | 2/2 |
| `dropUser` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 6 | 0 | 0 | 0 | 0 | 0 | 6 | 0 | 3 | 2/2 |
| `grantRolesToUser` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 1 | 0 | 0 | 0 | 0 | 0 | 1 | 0 | 1 | 3/3 |
| `revokeRolesFromUser` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 1 | 0 | 0 | 0 | 0 | 0 | 1 | 0 | 1 | 3/3 |
| `updateUser` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 12 | 0 | 0 | 0 | 0 | 0 | 10 | 2 | 2 | 10/10 |
| `usersInfo` | partial | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 43 | 0 | 0 | 0 | 0 | 0 | 41 | 2 | 11 | 6/6 |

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
| aggregation | 206 | 2 |
| expression | 17 | 0 |
| projection | 3 | 0 |
| query | 38 | 0 |
| update | 22 | 0 |
| window-functions | 32 | 0 |

### Operator inputs by role

Join declarations and index entries by role and symbol. Count an input once per role and symbol per raw request or required C command event. **OK** counts forms with at least one required successful command envelope, excluding explicit item errors. **C event** includes required started events on failure paths. **Linked** requires an occurrence and a rule citing its declaration page on the same step. No count implies a successful run or complete semantics.

| Role | Forms | OK | C event | Linked |
|---|---|---|---|---|
| expression | 154 | 153 | 153 | 153 |
| group | 23 | 23 | 23 | 23 |
| pipeline | 47 | 42 | 47 | 44 |
| projection | 3 | 3 | 3 | 3 |
| query | 39 | 39 | 39 | 39 |
| update | 22 | 22 | 22 | 22 |
| window | 32 | 32 | 32 | 32 |

Forms without a required successful raw example include `expression $vectorSearch`, `pipeline $listSearchIndexes`, `pipeline $queryStats`, `pipeline $search`, `pipeline $searchMeta`, `pipeline $vectorSearch`.

Use `coverage --operator '$max'` to inspect the four separate roles of one name. The syntax walk skips stored payloads, quoted literals, explain wrappers, replies and unrecognized contexts. See the guide for the exact limits.

### Operator notices and uncited pages

Include every page with a scope or deprecation notice and every page lacking rule evidence. A source notice never contributes a witness. A missing notice leaves the scope open.

| Page | Notice | Citing rules |
|---|---|---|
| `aggregation/accumulator.txt` | [deprecated 8.0](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/includes/server-side-js-deprecated.rst#L1) | 7 |
| `aggregation/function.txt` | [deprecated 8.0](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/includes/server-side-js-deprecated.rst#L1) | 4 |
| `aggregation/interface.txt` | [command index](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/operator/aggregation/interface.txt#L2) | 0 |
| `aggregation/listSearchIndexes.txt` | [Atlas only](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/includes/atlas-search-commands/atlas-only-db-command.rst#L3) | 1 |
| `aggregation/queryStats.txt` | [unsupported](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/includes/aggregation/queryStats/unsupported-warning.rst#L3) | 8 |
| `aggregation/queryStats/toggle-logging.txt` | [Atlas procedure](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/operator/aggregation/queryStats/toggle-logging.txt#L8), [Atlas logging policy](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/includes/aggregation/queryStats/logging-intro.rst#L1) | 0 |
| `aggregation/search.txt` | [Atlas Search index](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/operator/aggregation/search.txt#L10) | 1 |
| `aggregation/searchMeta.txt` | [Atlas only](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/operator/aggregation/searchMeta.txt#L25) | 1 |
| `aggregation/shardedDataDistribution.txt` | [mongos only](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/operator/aggregation/shardedDataDistribution.txt#L27) | 7 |
| `aggregation/substr.txt` | [deprecated 3.4](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/operator/aggregation/substr.txt#L21) | 2 |
| `aggregation/vectorSearch.txt` | [Atlas only](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/operator/aggregation/vectorSearch.txt#L15) | 3 |
| `query/where.txt` | [deprecated 8.0](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/includes/server-side-js-deprecated.rst#L1) | 5 |

## Server test commands

The [failpoint suite](README.md#test-commands) defines 14 separate histories. The public command table excludes this opt-in test interface.

## Published C driver tests

The [server fault suite](README.md#server-faults) exercises 272 published libmongoc cases with a private standalone or replica set. Each installation has a separate assertion link. The default suite excludes these controls.

The [router fault suite](README.md#router-faults) targets 62 transactions on two private routers. Two equivalent runner examples share declared histories.

The [discovery fault suite](README.md#discovery-faults) runs 26 pool programs with a separate control client. Each checks installation, entry counts and cleanup.

The [pool fault suite](README.md#pool-faults) observes 17 pool programs under installed server faults. Its public callbacks come from the Python observer.

The [driver helper suite](README.md#driver-helpers) adds 37 public API programs. The C driver retains its own verdict and capability limits.

The separate [pool event suite](README.md#pool-events) covers 28 published cases with a second driver. Run it explicitly. The default deployment and libmongoc totals exclude those programs.

The 435 unified files contain 1629 cases and 3890 operation nodes, including callbacks and thread bodies. Candidate means the published requirements admit an ordinary single, replica or sharded 8.0 deployment. Conditional cases require a different topology or additional settings. A source audit checks selected assertions against the model offline. Named history counts audited cases linked to a deployment or a synthetic peer. A link records an executable obligation, independent of its verdict. See [the case index](README.md#published-driver-cases) for scope and source links.

| Suite group | Cases | Candidate | Conditional | Other version | No common topology | Author skip | Runner exclusion | Source audit | Named history |
|---|---|---|---|---|---|---|---|---|---|
| auth | 6 | 0 | 6 | 0 | 0 | 0 | 0 | 0 | 0 |
| backpressure | 103 | 103 | 0 | 0 | 0 | 0 | 9 | 103 | 103 |
| causal_consistency | 18 | 18 | 0 | 0 | 0 | 0 | 1 | 18 | 18 |
| change_streams | 88 | 67 | 0 | 21 | 0 | 0 | 0 | 67 | 67 |
| client_side_encryption | 422 | 0 | 405 | 13 | 0 | 4 | 0 | 0 | 0 |
| collection-management | 9 | 9 | 0 | 0 | 0 | 0 | 0 | 9 | 9 |
| command-logging-and-monitoring | 68 | 58 | 1 | 9 | 0 | 0 | 2 | 58 | 58 |
| command_monitoring | 22 | 16 | 0 | 6 | 0 | 0 | 0 | 16 | 16 |
| crud | 364 | 238 | 0 | 126 | 0 | 0 | 0 | 238 | 238 |
| gridfs | 6 | 6 | 0 | 0 | 0 | 0 | 2 | 6 | 6 |
| index-management | 13 | 13 | 0 | 0 | 0 | 0 | 0 | 13 | 13 |
| load_balancers | 39 | 2 | 36 | 0 | 0 | 1 | 4 | 2 | 2 |
| mongodb-handshake | 1 | 1 | 0 | 0 | 0 | 0 | 0 | 1 | 1 |
| read_write_concern | 33 | 28 | 5 | 0 | 0 | 0 | 5 | 28 | 28 |
| retryable_reads | 68 | 36 | 32 | 0 | 0 | 0 | 21 | 36 | 36 |
| retryable_writes | 77 | 54 | 20 | 3 | 0 | 0 | 0 | 54 | 54 |
| server_discovery_and_monitoring | 54 | 43 | 9 | 2 | 0 | 0 | 48 | 43 | 43 |
| server_selection | 11 | 10 | 1 | 0 | 0 | 0 | 0 | 10 | 10 |
| sessions | 31 | 28 | 0 | 3 | 0 | 0 | 2 | 28 | 28 |
| transactions | 93 | 91 | 0 | 0 | 0 | 2 | 0 | 91 | 91 |
| unified | 62 | 52 | 4 | 5 | 0 | 1 | 4 | 52 | 52 |
| versioned_api | 41 | 37 | 4 | 0 | 0 | 0 | 0 | 41 | 41 |
| Total | 1629 | 910 | 523 | 188 | 0 | 8 | 98 | 914 | 914 |

The [C runner exclusions](README.md#c-runner-exclusions) are an independent column. Of 69 static selectors, 2 repeat an earlier entry and 3 have no match in this corpus. The rest cover 98 cases, including 81 ordinary candidates and 81 cases with a named contract history. A runner exclusion leaves the contract obligation in place.

### Published assertions

The [assertion index](README.md#published-assertions) records 8,705 source locations. Each operation contributes a result, error, expected success or explicit ignore. Group rows check sequence requirements, including groups that require silence. Individual events and log messages have separate rows. Modeled means the source assertion has a reviewed mapping to the executable contract. Partial covers a narrower observation. Open includes linked cases awaiting assertion review. Gated includes unmet prerequisites and version exclusions. Execution verdicts are separate.

| Kind | Sites | Modeled | Partial | Open | Gated | Ignored |
|---|---|---|---|---|---|---|
| success | 2269 | 1333 | 0 | 0 | 936 | 0 |
| result | 921 | 508 | 0 | 0 | 413 | 0 |
| error | 698 | 346 | 0 | 0 | 352 | 0 |
| ignored | 2 | 0 | 0 | 0 | 0 | 2 |
| eventGroups | 1201 | 679 | 0 | 0 | 522 | 0 |
| events | 2953 | 1503 | 0 | 0 | 1450 | 0 |
| expectLogMessages | 50 | 44 | 0 | 0 | 6 | 0 |
| messages | 144 | 123 | 0 | 0 | 21 | 0 |
| outcome | 467 | 323 | 0 | 0 | 144 | 0 |
| Total | 8705 | 4859 | 0 | 0 | 3844 | 2 |

| Suite group | Sites | Modeled | Partial | Open | Gated | Ignored |
|---|---|---|---|---|---|---|
| auth | 33 | 0 | 0 | 0 | 33 | 0 |
| backpressure | 799 | 799 | 0 | 0 | 0 | 0 |
| causal_consistency | 92 | 92 | 0 | 0 | 0 | 0 |
| change_streams | 537 | 383 | 0 | 0 | 154 | 0 |
| client_side_encryption | 1812 | 0 | 0 | 0 | 1812 | 0 |
| collection-management | 60 | 60 | 0 | 0 | 0 | 0 |
| command-logging-and-monitoring | 319 | 270 | 0 | 0 | 49 | 0 |
| command_monitoring | 99 | 73 | 0 | 0 | 26 | 0 |
| crud | 1248 | 834 | 0 | 0 | 414 | 0 |
| gridfs | 21 | 21 | 0 | 0 | 0 | 0 |
| index-management | 39 | 39 | 0 | 0 | 0 | 0 |
| load_balancers | 492 | 2 | 0 | 0 | 489 | 1 |
| mongodb-handshake | 8 | 8 | 0 | 0 | 0 | 0 |
| read_write_concern | 70 | 60 | 0 | 0 | 10 | 0 |
| retryable_reads | 618 | 202 | 0 | 0 | 416 | 0 |
| retryable_writes | 497 | 220 | 0 | 0 | 277 | 0 |
| server_discovery_and_monitoring | 534 | 431 | 0 | 0 | 103 | 0 |
| server_selection | 64 | 59 | 0 | 0 | 5 | 0 |
| sessions | 191 | 188 | 0 | 0 | 3 | 0 |
| transactions | 715 | 683 | 0 | 0 | 32 | 0 |
| unified | 312 | 290 | 0 | 0 | 21 | 1 |
| versioned_api | 145 | 145 | 0 | 0 | 0 | 0 |
| Total | 8705 | 4859 | 0 | 0 | 3844 | 2 |

## C driver entry points

Local C programs select 75 additional entry points outside the deployment totals. The URI runner excludes 22 [published cases](inventory/uri_cases.jsonl). The local results carry no deployment credit.

| Local suite | Programs | API calls | Distinct functions |
|---|---|---|---|
| driver-runtime | 1 | 13 | 7 |
| log-settings | 9 | 208 | 12 |
| socket-calls | 8 | 234 | 27 |
| tls-streams | 8 | 286 | 24 |
| uri-parser | 313 | 1057 | 21 |
| uri-settings | 88 | 881 | 42 |

- `client.socket_pair` remains mandatory during local source review. The accept and connect reference pages say milliseconds. The shared wait implementation uses a monotonic deadline in microseconds. The local schedules cover ready descriptors and an empty queue, leaving the positive timeout unit unresolved.
- `client.uri_exception_canonical` remains mandatory during local source review. Five published inputs specify non-boolean hostname canonicalization values. The C runner documents legacy boolean support. All five inputs failed at construction before any property could be checked.
- `client.uri_exception_dotted` remains mandatory during local source review. The four dotted database fixtures require success. Libmongoc rejects them, as anticipated in the C runner's dotted database exception. Keep the original validity requirement.
- `client.uri_exception_eager` remains mandatory during local source review. The C runner permits early rejection for certain invalid option values. Twenty-three of 25 matching inputs failed the required successful parse. Two met their published requirements. Keep each warning and validity check independent.
- `client.uri_exception_negative` remains mandatory during local source review. The upstream runner supplies its own warning for a negative timeout. Four cases produced no parser warning. The contract requires the actual driver callback.

The separate `driver-model` check has 134 cases covering 47 rules against a synthetic peer. They are excluded from deployment, command and call totals.

| Driver suite | C entry point | Cases |
|---|---|---|
| api | `mongoc_database_command_simple, mongoc_client_set_server_api` | 10 |
| bulk-errors | `mongoc_bulkwrite_execute` | 3 |
| commit | `mongoc_client_session_with_transaction` | 9 |
| concern-events | `mongoc_collection_insert_one, mongoc_apm_callbacks_new, mongoc_apm_set_command_started_cb, mongoc_apm_set_command_succeeded_cb, mongoc_apm_set_command_failed_cb, mongoc_client_set_apm_callbacks, mongoc_apm_callbacks_destroy` | 1 |
| count | `mongoc_collection_estimated_document_count` | 2 |
| error-api | `mongoc_client_set_error_api, mongoc_collection_insert_one` | 2 |
| exhaust | `mongoc_collection_find_with_opts` | 9 |
| grid-reject | `mongoc_gridfs_bucket_new, mongoc_stream_file_new, mongoc_stream_file_get_fd, mongoc_gridfs_bucket_upload_from_stream_with_id, mongoc_stream_close, mongoc_stream_destroy, mongoc_gridfs_bucket_destroy` | 4 |
| grid-removal | `mongoc_client_get_gridfs, mongoc_gridfs_remove_by_filename, mongoc_gridfs_destroy` | 3 |
| grid-status | `mongoc_client_get_gridfs, mongoc_gridfs_find_one_by_filename, mongoc_stream_gridfs_new, mongoc_stream_flush, mongoc_stream_close, mongoc_stream_destroy, mongoc_gridfs_file_get_id, mongoc_gridfs_file_destroy, mongoc_gridfs_destroy` | 2 |
| grid-write | `mongoc_gridfs_bucket_new, mongoc_gridfs_bucket_download_to_stream, mongoc_gridfs_bucket_destroy` | 4 |
| heartbeat-outage | `mongoc_client_pool_new_with_error, mongoc_client_pool_set_error_api, mongoc_client_pool_set_apm_callbacks, mongoc_client_pool_set_structured_log_opts, mongoc_client_pool_pop, mongoc_client_pool_push, mongoc_client_pool_destroy, mongoc_structured_log_get_level_name, mongoc_structured_log_get_component_name, mongoc_structured_log_entry_get_message_string, mongoc_structured_log_entry_message_as_bson, mongoc_structured_log_entry_get_level, mongoc_structured_log_entry_get_component, mongoc_apm_server_heartbeat_failed_get_awaited` | 3 |
| implicit-reads | `mongoc_collection_find_with_opts` | 5 |
| insert_many | `mongoc_collection_insert_many` | 12 |
| log-redaction | `mongoc_structured_log_opts_new, mongoc_structured_log_opts_set_handler, mongoc_structured_log_opts_set_max_level_for_all_components, mongoc_structured_log_opts_set_max_level_for_component, mongoc_structured_log_opts_get_max_level_for_component, mongoc_structured_log_opts_set_max_document_length, mongoc_structured_log_opts_get_max_document_length, mongoc_client_set_structured_log_opts, mongoc_structured_log_opts_destroy, mongoc_database_command_simple, mongoc_structured_log_get_component_name, mongoc_structured_log_get_level_name, mongoc_structured_log_entry_message_as_bson, mongoc_structured_log_entry_get_component, mongoc_structured_log_entry_get_level, mongoc_structured_log_entry_get_message_string` | 14 |
| metadata | `mongoc_client_append_metadata, mongoc_client_set_appname, mongoc_database_command_simple, mongoc_apm_callbacks_new, mongoc_apm_set_command_started_cb, mongoc_apm_set_command_succeeded_cb, mongoc_apm_set_command_failed_cb, mongoc_client_set_apm_callbacks, mongoc_apm_callbacks_destroy` | 8 |
| selection-outage | `mongoc_client_pool_new_with_error, mongoc_client_pool_set_error_api, mongoc_client_pool_set_apm_callbacks, mongoc_client_pool_set_structured_log_opts, mongoc_client_pool_pop, mongoc_client_pool_push, mongoc_client_pool_destroy, mongoc_collection_insert_one, mongoc_collection_create_bulk_operation_with_opts, mongoc_bulk_operation_insert_with_opts, mongoc_bulk_operation_execute, mongoc_bulk_operation_destroy, mongoc_bulkwrite_execute, mongoc_structured_log_get_component_name, mongoc_structured_log_get_level_name, mongoc_structured_log_entry_message_as_bson, mongoc_structured_log_entry_get_component, mongoc_structured_log_entry_get_level, mongoc_structured_log_entry_get_message_string` | 4 |
| silent-hints | `mongoc_collection_update_one, mongoc_collection_update_many, mongoc_collection_replace_one, mongoc_collection_delete_one, mongoc_collection_delete_many, mongoc_collection_find_and_modify_with_opts, mongoc_bulk_operation_execute` | 26 |
| visibility | `mongoc_apm_callbacks_new, mongoc_apm_set_command_started_cb, mongoc_apm_set_command_succeeded_cb, mongoc_client_set_apm_callbacks, mongoc_apm_callbacks_destroy, mongoc_database_command_simple` | 9 |
| write-errors | `mongoc_collection_insert_one, mongoc_collection_update_one, mongoc_collection_delete_one, mongoc_bulk_operation_execute` | 4 |

The pinned build installs 52 headers declaring 770 functions. The public include reaches 769 declarations, including transitive headers and expanded GridFS accessors. The separate OpenSSL implementation header is outside this count. Declarations alone do not establish link availability in a particular build.

Each explicitly modeled call counts once, even if the driver rejects it locally or sends multiple commands. Callback getters have separate counts for results checked inside a callback. Incidental adapter calls receive no credit. Use `coverage --details` for each declaration, its source location and counts by profile.

| Header | With a call | Without a call |
|---|---|---|
| `mongoc-apm.h` | 79 | 0 |
| `mongoc-bulk-operation.h` | 31 | 0 |
| `mongoc-bulkwrite.h` | 68 | 0 |
| `mongoc-change-stream.h` | 4 | 0 |
| `mongoc-client-pool.h` | 14 | 2 |
| `mongoc-client-session.h` | 41 | 0 |
| `mongoc-client-side-encryption.h` | 0 | 114 |
| `mongoc-client.h` | 41 | 4 |
| `mongoc-collection.h` | 43 | 0 |
| `mongoc-cursor.h` | 18 | 2 |
| `mongoc-database.h` | 26 | 0 |
| `mongoc-error.h` | 1 | 0 |
| `mongoc-find-and-modify.h` | 16 | 0 |
| `mongoc-gridfs-bucket.h` | 12 | 0 |
| `mongoc-gridfs-file-list.h` | 3 | 0 |
| `mongoc-gridfs-file.h` | 23 | 0 |
| `mongoc-gridfs.h` | 10 | 0 |
| `mongoc-handshake.h` | 0 | 1 |
| `mongoc-init.h` | 0 | 2 |
| `mongoc-log.h` | 0 | 6 |
| `mongoc-oidc-callback.h` | 0 | 16 |
| `mongoc-optional.h` | 5 | 0 |
| `mongoc-rand.h` | 0 | 3 |
| `mongoc-read-concern.h` | 7 | 0 |
| `mongoc-read-prefs.h` | 13 | 0 |
| `mongoc-server-api.h` | 10 | 0 |
| `mongoc-server-description.h` | 9 | 0 |
| `mongoc-sleep.h` | 0 | 2 |
| `mongoc-socket.h` | 0 | 17 |
| `mongoc-ssl.h` | 0 | 1 |
| `mongoc-stream-buffered.h` | 1 | 0 |
| `mongoc-stream-file.h` | 2 | 1 |
| `mongoc-stream-gridfs.h` | 1 | 0 |
| `mongoc-stream-socket.h` | 0 | 2 |
| `mongoc-stream-tls.h` | 0 | 3 |
| `mongoc-stream.h` | 13 | 2 |
| `mongoc-structured-log.h` | 14 | 4 |
| `mongoc-topology-description.h` | 6 | 0 |
| `mongoc-uri.h` | 12 | 39 |
| `mongoc-version-functions.h` | 0 | 5 |
| `mongoc-write-concern.h` | 20 | 0 |
