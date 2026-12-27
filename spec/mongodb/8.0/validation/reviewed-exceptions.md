# First differences requiring further evidence

At `fa08d58a93`, MongoDB 8.0.38 differed on 1,082 steps.
Of the 646 first differences, 502 have a matching
second prediction. The other **144** appear below in **49 topics**.
Another 436 differences occurred later in those histories.
All primary differences remain open. A matching second prediction can test
a different part of the response. No later failure is presumed to be a consequence
of the first. Private C programs have their own report.

Each position identifies the suite, history and one-based step. A star means both
predictions differed. The remaining positions had no second verdict. The links
give the exact clauses and their sources. The next checks are proposals for
isolating differences, independent of whether the inputs already have controls.

| Work | Topics | Both differed | No second verdict |
|---|---:|---:|---:|
| Numerical, type and plan boundaries | 12 | 34 | 19 |
| Command outcomes and state changes | 7 | 0 | 13 |
| Deadlines and convergence | 12 | 6 | 28 |
| Driver calls and observer events | 18 | 0 | 44 |
| Total | 49 | 40 | 104 |

## Numerical, type and plan boundaries

### Isolated R40 intervals

All three dated R40 tables include 3.35. A rounded fortieth root has a separate verdict. Neither calculation can import a returned edge.

At the 3.15 to 3.55 transition check the lower and upper neighbors separately with exact integer keys. Keep the preceding and following intervals as controls.

[`bucket.r40_formula`](https://github.com/makodb/mako/blob/fa08d58a93218d309d58ebb32e6ad60bb7db3d1c/spec/mongodb/8.0/rules.json#L4295), [`bucket.r40_nominal`](https://github.com/makodb/mako/blob/fa08d58a93218d309d58ebb32e6ad60bb7db3d1c/spec/mongodb/8.0/rules.json#L4294), [`client.bucket_r40_formula`](https://github.com/makodb/mako/blob/fa08d58a93218d309d58ebb32e6ad60bb7db3d1c/spec/mongodb/8.0/rules.json#L4297), [`client.bucket_r40_nominal`](https://github.com/makodb/mako/blob/fa08d58a93218d309d58ebb32e6ad60bb7db3d1c/spec/mongodb/8.0/rules.json#L4296)

- `all / aggregate-r40_table_above / 22*`
- `all / aggregate-r40_table_below / 23*`
- `all / aggregate-r40_table_exact / 22*`
- `all / aggregate-r40_table_high / 22*`
- `all / aggregate-r40_table_low / 22*`
- `all / aggregate-r40_table_middle / 22*`
- `all / driver-r40_table_above / 22*`
- `all / driver-r40_table_below / 23*`
- `all / driver-r40_table_exact / 22*`
- `all / driver-r40_table_high / 22*`
- `all / driver-r40_table_low / 22*`
- `all / driver-r40_table_middle / 22*`

### Preferred bucket boundaries

Use the cited nominal series for the primary endpoints. Keep the rounded root computation independent.

Split each failing multi-key case by selected endpoint. Compare the predecessor and successor separately at the same scale.

[`bucket.root_series`](https://github.com/makodb/mako/blob/fa08d58a93218d309d58ebb32e6ad60bb7db3d1c/spec/mongodb/8.0/rules.json#L3946), [`bucket.series`](https://github.com/makodb/mako/blob/fa08d58a93218d309d58ebb32e6ad60bb7db3d1c/spec/mongodb/8.0/rules.json#L3936), [`client.bucket_root_series`](https://github.com/makodb/mako/blob/fa08d58a93218d309d58ebb32e6ad60bb7db3d1c/spec/mongodb/8.0/rules.json#L3948), [`client.bucket_series`](https://github.com/makodb/mako/blob/fa08d58a93218d309d58ebb32e6ad60bb7db3d1c/spec/mongodb/8.0/rules.json#L3947)

- `all / aggregate-preferred_E12 / 2*`
- `all / aggregate-preferred_E192 / 2*`
- `all / aggregate-preferred_E24 / 2*`
- `all / aggregate-preferred_E6 / 3*`
- `all / aggregate-preferred_R40 / 2*`
- `all / aggregate-preferred_R80 / 2*`
- `all / driver-preferred_E12 / 2*`
- `all / driver-preferred_E192 / 2*`
- `all / driver-preferred_E24 / 2*`
- `all / driver-preferred_E6 / 3*`
- `all / driver-preferred_R40 / 2*`
- `all / driver-preferred_R80 / 2*`

### Percentiles at nonpositive maxima

The release percentile tests require actual extrema even for approximate interior quantiles. Keep the endpoint positions exact.

Separate all-negative, zero and positive singletons, then add one smaller value to each. Test repeated endpoints on both transport paths.

[`client.quantile_maximum`](https://github.com/makodb/mako/blob/fa08d58a93218d309d58ebb32e6ad60bb7db3d1c/spec/mongodb/8.0/rules.json#L1243), [`quantile.maximum`](https://github.com/makodb/mako/blob/fa08d58a93218d309d58ebb32e6ad60bb7db3d1c/spec/mongodb/8.0/rules.json#L1242)

- `all / aggregate-percentile_edges_negative / 2`
- `all / aggregate-percentile_edges_zero / 2`
- `all / aggregate-percentile_group / 2`
- `all / aggregate-percentile_group_zero / 2`
- `all / driver-quantile_acc / 2`

### Consecutive preferred bucket intervals

The shared cut must separate adjacent interior keys even when the two candidate tables disagree on the numeric cut.

Localize the first violated adjacency. Test that pair alone and in the full decade, with the same sorted input.

[`bucket.chain`](https://github.com/makodb/mako/blob/fa08d58a93218d309d58ebb32e6ad60bb7db3d1c/spec/mongodb/8.0/rules.json#L5136), [`client.bucket_chain`](https://github.com/makodb/mako/blob/fa08d58a93218d309d58ebb32e6ad60bb7db3d1c/spec/mongodb/8.0/rules.json#L5137)

- `all / aggregate-bucket_chain_R40 / 2`
- `all / aggregate-bucket_chain_R80 / 2`
- `all / driver-bucket_chain_R40 / 2`
- `all / driver-bucket_chain_R80 / 2`

### Existing first row in a densified partition

An existing row at the first occupied step must survive exactly once when the partition is backfilled from the global minimum.

Compare explicit and full bounds on the same two partitions. Check synthetic and stored rows separately for both dates and integers.

[`client.occupied`](https://github.com/makodb/mako/blob/fa08d58a93218d309d58ebb32e6ad60bb7db3d1c/spec/mongodb/8.0/rules.json#L1232), [`gaps.occupied`](https://github.com/makodb/mako/blob/fa08d58a93218d309d58ebb32e6ad60bb7db3d1c/spec/mongodb/8.0/rules.json#L1231)

- `all / aggregate-dense_date_occupied / 2`
- `all / aggregate-dense_first / 2`
- `all / aggregate-dense_occupied / 2`
- `all / driver-dense_occupied / 2`

### Preferred intervals at two decimal scales

Membership, tolerance of decimal endpoints and exact binary64 coefficient products are distinct requirements.

Report the first incorrect edge and its error in units of the last place at each scale. Check the ordered identifiers independently.

[`bucket.coefficient`](https://github.com/makodb/mako/blob/fa08d58a93218d309d58ebb32e6ad60bb7db3d1c/spec/mongodb/8.0/rules.json#L4287), [`bucket.decade`](https://github.com/makodb/mako/blob/fa08d58a93218d309d58ebb32e6ad60bb7db3d1c/spec/mongodb/8.0/rules.json#L4286), [`client.bucket_coefficient`](https://github.com/makodb/mako/blob/fa08d58a93218d309d58ebb32e6ad60bb7db3d1c/spec/mongodb/8.0/rules.json#L4289), [`client.bucket_decade`](https://github.com/makodb/mako/blob/fa08d58a93218d309d58ebb32e6ad60bb7db3d1c/spec/mongodb/8.0/rules.json#L4288)

- `all / aggregate-bucket_decade_R40_10_0 / 2*`
- `all / aggregate-bucket_decade_R40_1_0 / 2*`
- `all / driver-bucket_decade_R40_10_0 / 2*`
- `all / driver-bucket_decade_R40_1_0 / 2*`

### Removable sum type

The removable sum tests specify exact BSON widths. The public promotion rule supplies a distinct prediction.

Separate width transitions on admission, eviction and signed overflow. Check each frame on both engine profiles.

[`client.promoted_size`](https://github.com/makodb/mako/blob/fa08d58a93218d309d58ebb32e6ad60bb7db3d1c/spec/mongodb/8.0/rules.json#L3327), [`client.removable_size`](https://github.com/makodb/mako/blob/fa08d58a93218d309d58ebb32e6ad60bb7db3d1c/spec/mongodb/8.0/rules.json#L3326), [`window.promoted_size`](https://github.com/makodb/mako/blob/fa08d58a93218d309d58ebb32e6ad60bb7db3d1c/spec/mongodb/8.0/rules.json#L3325), [`window.removable_size`](https://github.com/makodb/mako/blob/fa08d58a93218d309d58ebb32e6ad60bb7db3d1c/spec/mongodb/8.0/rules.json#L3324)

- `all / aggregate-fold_sliding / 2*`
- `all / aggregate-fold_sliding_forceClassicEngine / 5*`
- `all / aggregate-fold_sliding_trySbeEngine / 5*`
- `all / driver-fold_sliding / 2*`

### Local sampling plans

For the split sample, test the strict five percent threshold on each shard. The final merger cannot establish local plan selection.

Vary the requested sample just below, at and above ten per 200-row shard. Identify the failing local source before checking the merge plan.

[`client.sample_local_plan`](https://github.com/makodb/mako/blob/fa08d58a93218d309d58ebb32e6ad60bb7db3d1c/spec/mongodb/8.0/rules.json#L4500), [`sample.local_plan`](https://github.com/makodb/mako/blob/fa08d58a93218d309d58ebb32e6ad60bb7db3d1c/spec/mongodb/8.0/rules.json#L4499)

- `all / driver-shard_sample_merge / 15`
- `all / shard_sample_merge / 23`

### Repeated time zone

Keep rejection with the parse fallback separate from accepting a redundant UTC name. Neither reading authorizes discarding a nonzero offset.

Isolate one suffix and zone per history. Check the standalone Z and explicit timezone controls before testing their combination.

[`client.input_zone_controls`](https://github.com/makodb/mako/blob/fa08d58a93218d309d58ebb32e6ad60bb7db3d1c/spec/mongodb/8.0/rules.json#L4330), [`client.input_zone_equivalent`](https://github.com/makodb/mako/blob/fa08d58a93218d309d58ebb32e6ad60bb7db3d1c/spec/mongodb/8.0/rules.json#L4331), [`date.input_zone_controls`](https://github.com/makodb/mako/blob/fa08d58a93218d309d58ebb32e6ad60bb7db3d1c/spec/mongodb/8.0/rules.json#L4328), [`date.input_zone_equivalent`](https://github.com/makodb/mako/blob/fa08d58a93218d309d58ebb32e6ad60bb7db3d1c/spec/mongodb/8.0/rules.json#L4329)

- `all / aggregate-calendar_input_zone_z / 2*`
- `all / driver-calendar_input_zone_z / 2*`

### Sampling plan

The manual uses strictly below five percent for the random cursor. The release examples on either side leave equality untested.

Check 49, 50 and 51 of 1,000 with one unchanged namespace. Verify the selected stage and its source independently of output size.

[`client.sample_plan`](https://github.com/makodb/mako/blob/fa08d58a93218d309d58ebb32e6ad60bb7db3d1c/spec/mongodb/8.0/rules.json#L4484), [`sample.scan_plan`](https://github.com/makodb/mako/blob/fa08d58a93218d309d58ebb32e6ad60bb7db3d1c/spec/mongodb/8.0/rules.json#L4482)

- `all / driver-plan_sample_1000_50 / 2`
- `all / transactions-plan_sample_1000_50 / 2`

### Fractional sample size

The manual calls size an integer. The public zero and negative cases supply no conversion for a positive fraction.

Pair the raw request with a monitored C request. Compare 1, 1.0, 1.5 and 2 on identical populations. Use cardinality and membership without comparing random selections.

[`sample.fraction`](https://github.com/makodb/mako/blob/fa08d58a93218d309d58ebb32e6ad60bb7db3d1c/spec/mongodb/8.0/rules.json#L1261)

- `all / aggregate-random_size_fraction / 2`

### Single-value deviation on the classic engine

The classic population deviation example requires a double zero for one numeric input. Empty and nonnumeric inputs remain separate.

Check numeric equality, BSON width and null independently in otherwise identical single-row and empty windows.

[`window.classic_zero`](https://github.com/makodb/mako/blob/fa08d58a93218d309d58ebb32e6ad60bb7db3d1c/spec/mongodb/8.0/rules.json#L2594)

- `all / aggregate-window_forceClassicEngine / 5`

## Command outcomes and state changes

### Rotation comment in the log

The rotation comment must be present in the specified log output. A slow-command record only establishes diagnostic visibility.

Compare rename and reopen with the same selectors, bytes and diagnostic settings. Track the destination file and assess the rotation record separately.

[`log.comment`](https://github.com/makodb/mako/blob/fa08d58a93218d309d58ebb32e6ad60bb7db3d1c/spec/mongodb/8.0/rules.json#L1534)

- `all / log-rename / 3`
- `all / log-rename-both / 1`
- `all / log-reopen / 1`
- `all / log-reopen-both / 1`

### Draining a shard with the balancer paused

With balancing disabled the removal request should remain ongoing even with no remaining ownership. Check status and actual membership independently.

Keep a zero-responsibility shard and a shard with one remaining responsibility as separate controls. Verify the balancer state at each removal poll.

[`owners.wait_balancer`](https://github.com/makodb/mako/blob/fa08d58a93218d309d58ebb32e6ad60bb7db3d1c/spec/mongodb/8.0/rules.json#L1789)

- `all / owners_drain_paused / 6`
- `all / owners_last_ordinary / 30`

### Reconfiguration with binary force

The documented Boolean force field has a type check and a separate configuration postcondition. A stale control can follow an accepted bad request.

Read the installed version after the binary request and before a control. Run the valid control from a fresh replica configuration as well.

[`client.admin_option`](https://github.com/makodb/mako/blob/fa08d58a93218d309d58ebb32e6ad60bb7db3d1c/spec/mongodb/8.0/rules.json#L4067), [`option.admin_type`](https://github.com/makodb/mako/blob/fa08d58a93218d309d58ebb32e6ad60bb7db3d1c/spec/mongodb/8.0/rules.json#L4066)

- `all / admin_type_config_force / 3`
- `all / driver-admin_type_config_force / 3`

### Stepdown with binary force

The stepdown Boolean and the resulting primary state are distinct obligations. A later loss of primary can affect the valid control.

Isolate binary and Boolean attempts on fresh single-member sets. Observe command status and member state separately before recovery.

[`client.step_option`](https://github.com/makodb/mako/blob/fa08d58a93218d309d58ebb32e6ad60bb7db3d1c/spec/mongodb/8.0/rules.json#L4073), [`option.operation_type`](https://github.com/makodb/mako/blob/fa08d58a93218d309d58ebb32e6ad60bb7db3d1c/spec/mongodb/8.0/rules.json#L4069)

- `all / driver-operation_type_stepdown_force / 4`
- `all / operation_type_stepdown_force / 4`

### Hashed key selection

The explicit hashed-key restriction on find remains in force even on a chunk without a jumbo marker.

Compare find and bounds on the same hashed range. Check command status independently of whether the marker was already absent.

[`chunk.clear_hashed`](https://github.com/makodb/mako/blob/fa08d58a93218d309d58ebb32e6ad60bb7db3d1c/spec/mongodb/8.0/rules.json#L1011)

- `all / place_chunks_hashed / 8`

### Lookup participant counters

Check the lookup participant count and commit category against the router’s own baseline. Later metrics can change without changing the result rows.

Separate lookup targeting, participant enlistment and commit counters. Poll only the initiating router during a quiescent interval.

[`enlist.counters`](https://github.com/makodb/mako/blob/fa08d58a93218d309d58ebb32e6ad60bb7db3d1c/spec/mongodb/8.0/rules.json#L3431)

- `all / transactions-lookup_both / 26`

### Query statistics privileges

The plain query statistics grant should admit the untransformed request. The disputed transformed-only grant is a separate experiment.

Check grants, authenticated identity, command status and empty cursor independently. Keep the row-suppressing filter in place.

[`client.stats_admitted`](https://github.com/makodb/mako/blob/fa08d58a93218d309d58ebb32e6ad60bb7db3d1c/spec/mongodb/8.0/rules.json#L4466)

- `all / driver-query_stats_privileges_plain_raw / 8`

## Deadlines and convergence

### Change stream deadlines

A blocking stream read spends a total deadline. The maxAwaitTimeMS constructor constraint is separately testable without waiting.

Group by open-time rejection versus iteration. On a valid open count getMore starts and time the blocking call on both topologies.

[`client.timeout_stream_await`](https://github.com/makodb/mako/blob/fa08d58a93218d309d58ebb32e6ad60bb7db3d1c/spec/mongodb/8.0/rules.json#L4891), [`client.timeout_stream_block`](https://github.com/makodb/mako/blob/fa08d58a93218d309d58ebb32e6ad60bb7db3d1c/spec/mongodb/8.0/rules.json#L4890)

- `driver-helpers / stream_deadline_test_replica_block / 1`
- `driver-helpers / stream_deadline_test_replica_equal / 1`
- `driver-helpers / stream_deadline_test_replica_greater / 1`
- `driver-helpers / stream_deadline_test_routers_block / 1`
- `driver-helpers / stream_deadline_test_routers_equal / 1`
- `driver-helpers / stream_deadline_test_routers_greater / 1`

### Session cleanup deadline and abort suppression

The timeout example requires a surfaced timeout. The session cleanup text independently requires suppressing abort errors.

Separate abort start, server delay entry, elapsed budget and the public return status on replica and router profiles. Check whether either predicate fails before timing.

[`client.timeout_end_session`](https://github.com/makodb/mako/blob/fa08d58a93218d309d58ebb32e6ad60bb7db3d1c/spec/mongodb/8.0/rules.json#L4883), [`client.timeout_end_suppress`](https://github.com/makodb/mako/blob/fa08d58a93218d309d58ebb32e6ad60bb7db3d1c/spec/mongodb/8.0/rules.json#L4884)

- `driver-helpers / timeout_node_replica_client / 1*`
- `driver-helpers / timeout_node_replica_operation / 1*`
- `driver-helpers / timeout_node_replica_session / 1*`
- `driver-helpers / timeout_node_router_client / 1*`
- `driver-helpers / timeout_node_router_operation / 1*`
- `driver-helpers / timeout_node_router_session / 1*`

### Deadline without a selectable server

Retain the published 15 ms server-selection limit and the requirement for no ping event.

Measure client construction and ping separately. Distinguish selection timeout type from elapsed time on an unresolvable private seed.

[`client.timeout_no_server`](https://github.com/makodb/mako/blob/fa08d58a93218d309d58ebb32e6ad60bb7db3d1c/spec/mongodb/8.0/rules.json#L4882)

- `driver-helpers / helper_timeout_unresolved_1 / 1`
- `driver-helpers / helper_timeout_unresolved_2 / 1`
- `driver-helpers / helper_timeout_unresolved_3 / 1`
- `driver-helpers / helper_timeout_unresolved_4 / 1`

### GridFS lifetime across idle time

The GridFS deadline covers caller idle time after stream creation. Check upload termination and download reads individually.

Separate a local timeout from a late file command, then check partial-file cleanup using a fresh operation.

[`client.timeout_grid_lifetime`](https://github.com/makodb/mako/blob/fa08d58a93218d309d58ebb32e6ad60bb7db3d1c/spec/mongodb/8.0/rules.json#L4889)

- `driver-helpers / grid_lifetime_abort / 1`
- `driver-helpers / grid_lifetime_close / 1`
- `driver-helpers / grid_lifetime_read / 1`

### Prepared transaction and default acquisition interval

For omission and the two explicit default spellings, keep the 90-second claim separate from short-deadline behavior.

Bound the wait on both sides. Record whether the error preceded release and verify cleanup, including any lock acquired after release.

[`backup.default_wait`](https://github.com/makodb/mako/blob/fa08d58a93218d309d58ebb32e6ad60bb7db3d1c/spec/mongodb/8.0/rules.json#L5265)

- `all / prepared_fsync_default_field / 7`
- `all / prepared_fsync_default_omitted / 7`
- `all / prepared_fsync_default_syntax / 7`

### Transaction session defaults and callback budgets

A transaction callback shares the selected client, session or operation budget across its constituent calls.

Compare remaining time at the first operation, after the pause and at commit. Keep visibility and durability checks independent of the clock.

[`client.session_budget_callback_client`](https://github.com/makodb/mako/blob/fa08d58a93218d309d58ebb32e6ad60bb7db3d1c/spec/mongodb/8.0/rules.json#L5598), [`client.session_budget_callback_operation`](https://github.com/makodb/mako/blob/fa08d58a93218d309d58ebb32e6ad60bb7db3d1c/spec/mongodb/8.0/rules.json#L5604), [`client.session_budget_callback_session`](https://github.com/makodb/mako/blob/fa08d58a93218d309d58ebb32e6ad60bb7db3d1c/spec/mongodb/8.0/rules.json#L5601)

- `driver-helpers / session_deadline_callback_client / 1`
- `driver-helpers / session_deadline_callback_operation / 1`
- `driver-helpers / session_deadline_callback_session / 1`

### Abort deadline after callback timeout

A timed-out transaction callback can still attempt abort with a fresh budget. Both event pairs and both delay entries matter.

Compare the failed write and abort attempts individually. Use a single delayed abort control to distinguish suppressed errors from skipped work.

[`client.timeout_callback_abort`](https://github.com/makodb/mako/blob/fa08d58a93218d309d58ebb32e6ad60bb7db3d1c/spec/mongodb/8.0/rules.json#L4885)

- `driver-helpers / timeout_replica_callback / 1`
- `driver-helpers / timeout_router_callback / 1`

### Connection handshake timing

The authentication delay falls between the operation and selection limits. Which limit expires can change the public result.

Check the two orders independently. Record handshake completion and operation start separately from wall-clock time.

[`client.fault_timeout_handshake_selection`](https://github.com/makodb/mako/blob/fa08d58a93218d309d58ebb32e6ad60bb7db3d1c/spec/mongodb/8.0/rules.json#L4881)

- `authentication-monitoring / auth_timeout_operation / 1`
- `authentication-monitoring / auth_timeout_selection / 1`

### Socket deadlines and partial replies

The deadline applies between encoding, writing and reading. A written request can leave a connection unsafe for reuse.

Check write and read counts, checkout status and connection reuse independently for each inserted delay. Preserve the follow-up request.

[`client.socket_clock_encoder`](https://github.com/makodb/mako/blob/fa08d58a93218d309d58ebb32e6ad60bb7db3d1c/spec/mongodb/8.0/rules.json#L5665), [`client.socket_clock_written`](https://github.com/makodb/mako/blob/fa08d58a93218d309d58ebb32e6ad60bb7db3d1c/spec/mongodb/8.0/rules.json#L5666)

- `driver-helpers / socket_clock_encoder / 1`
- `driver-helpers / socket_clock_written / 1`

### Background authentication deadlines

A background connection has no waiting operation whose deadline can determine its authentication outcome.

Check the delayed continuation count, readiness and closure before any foreground checkout. Compare with an undelayed control.

[`client.fault_timeout_background`](https://github.com/makodb/mako/blob/fa08d58a93218d309d58ebb32e6ad60bb7db3d1c/spec/mongodb/8.0/rules.json#L4879)

- `authentication-monitoring / auth_timeout_background / 1`

### Prepared transaction and backup deadline

The field-table spelling must cause an error before the conflicting prepared write is released. A client timeout supplies no server verdict.

Compare the request deadline with lock acquisition after an independent release. Preserve response ordering and distinguish a missed upper bound from an early error.

[`backup.wait`](https://github.com/makodb/mako/blob/fa08d58a93218d309d58ebb32e6ad60bb7db3d1c/spec/mongodb/8.0/rules.json#L3702)

- `all / prepared_fsync_deadline / 7`

### Prepared transaction and syntax deadline

The shorter syntax spelling has its own deadline experiment. The field table is the source for the unit.

Contrast syntax and table spellings under the same conflict, with a no-conflict control and a separately timed observer.

[`backup.syntax_wait`](https://github.com/makodb/mako/blob/fa08d58a93218d309d58ebb32e6ad60bb7db3d1c/spec/mongodb/8.0/rules.json#L4023)

- `all / prepared_fsync_syntax_deadline / 7`

## Driver calls and observer events

### Traced cursor iteration

Caller-driven iteration and gathering all records in a single call have separate span ownership requirements.

Partition by iteration mode. Check completion after each batch, linkage, sent versus returned IDs and error placement independently of cleanup.

[`client.span_cursor_command_ids`](https://github.com/makodb/mako/blob/fa08d58a93218d309d58ebb32e6ad60bb7db3d1c/spec/mongodb/8.0/rules.json#L5507), [`client.span_cursor_driven`](https://github.com/makodb/mako/blob/fa08d58a93218d309d58ebb32e6ad60bb7db3d1c/spec/mongodb/8.0/rules.json#L5505), [`client.span_cursor_error`](https://github.com/makodb/mako/blob/fa08d58a93218d309d58ebb32e6ad60bb7db3d1c/spec/mongodb/8.0/rules.json#L5513), [`client.span_cursor_finish`](https://github.com/makodb/mako/blob/fa08d58a93218d309d58ebb32e6ad60bb7db3d1c/spec/mongodb/8.0/rules.json#L5506), [`client.span_cursor_gather`](https://github.com/makodb/mako/blob/fa08d58a93218d309d58ebb32e6ad60bb7db3d1c/spec/mongodb/8.0/rules.json#L5504), [`client.span_cursor_operation_ids`](https://github.com/makodb/mako/blob/fa08d58a93218d309d58ebb32e6ad60bb7db3d1c/spec/mongodb/8.0/rules.json#L5508), [`client.span_cursor_sent_type`](https://github.com/makodb/mako/blob/fa08d58a93218d309d58ebb32e6ad60bb7db3d1c/spec/mongodb/8.0/rules.json#L5512), [`client.span_cursor_types`](https://github.com/makodb/mako/blob/fa08d58a93218d309d58ebb32e6ad60bb7db3d1c/spec/mongodb/8.0/rules.json#L5509)

- `driver-helpers / trace_cursor_command_ids / 1`
- `driver-helpers / trace_cursor_driven / 1`
- `driver-helpers / trace_cursor_error / 1`
- `driver-helpers / trace_cursor_finish / 1`
- `driver-helpers / trace_cursor_gather / 1`
- `driver-helpers / trace_cursor_operation_ids / 1`
- `driver-helpers / trace_cursor_sent_type / 1`
- `driver-helpers / trace_cursor_types / 1`

### Trace error placement and redaction

A retry can succeed while its first command span still carries a failure. Operation and command error attribution stay separate.

Match each failed attempt to its event. Check status, server code and application exception category independently, with a no-retry control.

[`client.span_network_app`](https://github.com/makodb/mako/blob/fa08d58a93218d309d58ebb32e6ad60bb7db3d1c/spec/mongodb/8.0/rules.json#L5501), [`client.span_network_command`](https://github.com/makodb/mako/blob/fa08d58a93218d309d58ebb32e6ad60bb7db3d1c/spec/mongodb/8.0/rules.json#L5500), [`client.span_retry_first`](https://github.com/makodb/mako/blob/fa08d58a93218d309d58ebb32e6ad60bb7db3d1c/spec/mongodb/8.0/rules.json#L5496), [`client.span_server_app`](https://github.com/makodb/mako/blob/fa08d58a93218d309d58ebb32e6ad60bb7db3d1c/spec/mongodb/8.0/rules.json#L5498), [`client.span_server_code`](https://github.com/makodb/mako/blob/fa08d58a93218d309d58ebb32e6ad60bb7db3d1c/spec/mongodb/8.0/rules.json#L5497)

- `driver-helpers / trace_error_network_app / 1`
- `driver-helpers / trace_error_network_command / 1`
- `driver-helpers / trace_error_retry_first / 1`
- `driver-helpers / trace_error_server_app / 1`
- `driver-helpers / trace_error_server_code / 1`

### Find trace configuration and span fields

The find contract covers the port type, span kind and filtered query text. Treat the observation bridge as a distinct boundary.

Check the exported endpoint type, presence of parseable text, omitted fields and equality of allowed fields separately. Retain no query payload.

[`client.span_document`](https://github.com/makodb/mako/blob/fa08d58a93218d309d58ebb32e6ad60bb7db3d1c/spec/mongodb/8.0/rules.json#L5486), [`client.span_endpoint`](https://github.com/makodb/mako/blob/fa08d58a93218d309d58ebb32e6ad60bb7db3d1c/spec/mongodb/8.0/rules.json#L5485), [`client.span_kind`](https://github.com/makodb/mako/blob/fa08d58a93218d309d58ebb32e6ad60bb7db3d1c/spec/mongodb/8.0/rules.json#L5488), [`client.span_omissions`](https://github.com/makodb/mako/blob/fa08d58a93218d309d58ebb32e6ad60bb7db3d1c/spec/mongodb/8.0/rules.json#L5490)

- `driver-helpers / trace_fields_document / 1`
- `driver-helpers / trace_fields_endpoint / 1`
- `driver-helpers / trace_fields_kind / 1`
- `driver-helpers / trace_fields_omissions / 1`

### Structured connection logs

An explicit zero is a supplied pool setting. The structured creation log and pool events have separate obligations.

Contrast explicit zero with omission for each setting. Distinguish logging omission from constructor rejection or a changed runtime limit.

[`client.pool_log_zero`](https://github.com/makodb/mako/blob/fa08d58a93218d309d58ebb32e6ad60bb7db3d1c/spec/mongodb/8.0/rules.json#L5691), [`client.pool_log_zero_idle`](https://github.com/makodb/mako/blob/fa08d58a93218d309d58ebb32e6ad60bb7db3d1c/spec/mongodb/8.0/rules.json#L5697), [`client.pool_log_zero_minimum`](https://github.com/makodb/mako/blob/fa08d58a93218d309d58ebb32e6ad60bb7db3d1c/spec/mongodb/8.0/rules.json#L5700), [`client.pool_log_zero_wait`](https://github.com/makodb/mako/blob/fa08d58a93218d309d58ebb32e6ad60bb7db3d1c/spec/mongodb/8.0/rules.json#L5698)

- `driver-helpers / pool_log_zero / 1`
- `driver-helpers / pool_log_zero_idle / 1`
- `driver-helpers / pool_log_zero_minimum / 1`
- `driver-helpers / pool_log_zero_wait / 1`

### Human OIDC options in connection strings

Human OIDC host restrictions supplied by URI must cause a configuration error before the callback. Error attribution is separate.

Check constructor result, option name and callback count independently on the direct and deferred SRV forms. Keep external resolution disabled.

[`client.oidc_human_uri`](https://github.com/makodb/mako/blob/fa08d58a93218d309d58ebb32e6ad60bb7db3d1c/spec/mongodb/8.0/rules.json#L4939), [`client.oidc_srv_uri`](https://github.com/makodb/mako/blob/fa08d58a93218d309d58ebb32e6ad60bb7db3d1c/spec/mongodb/8.0/rules.json#L5274)

- `driver-helpers / human_oidc_1_7 / 1`
- `driver-helpers / human_oidc_1_7b / 1`
- `driver-helpers / human_oidc_1_7srv / 1`

### Operation timeout inheritance

A negative timeout must fail locally at each applicable Node option scope before a find starts.

Distinguish rejection at option binding from dispatch and from an immediate timeout. Test zero and positive values at the same scope.

[`client.budget_negative_collection`](https://github.com/makodb/mako/blob/fa08d58a93218d309d58ebb32e6ad60bb7db3d1c/spec/mongodb/8.0/rules.json#L5570), [`client.budget_negative_database`](https://github.com/makodb/mako/blob/fa08d58a93218d309d58ebb32e6ad60bb7db3d1c/spec/mongodb/8.0/rules.json#L5567), [`client.budget_negative_operation`](https://github.com/makodb/mako/blob/fa08d58a93218d309d58ebb32e6ad60bb7db3d1c/spec/mongodb/8.0/rules.json#L5573)

- `driver-helpers / budget_scope_negative_collection / 1`
- `driver-helpers / budget_scope_negative_database / 1`
- `driver-helpers / budget_scope_negative_operation / 1`

### Cursor checkout behind the load balancer

A load-balanced cursor must retain its checkout until exhaustion, explicit close or a terminal error as applicable.

Use the published operation location to distinguish an unexpected cursor result from checkout accounting. Check final pool state separately.

[`client.fault_lb_cursor`](https://github.com/makodb/mako/blob/fa08d58a93218d309d58ebb32e6ad60bb7db3d1c/spec/mongodb/8.0/rules.json#L3037)

- `balanced-pools / balanced-cursors-3 / 1`
- `balanced-pools / balanced-cursors-5 / 1`

### Cursor operation spans

The transaction parent and the live cursor identifier have distinct lifetimes. A final zero reply cannot replace a sent identifier.

Use the Java span tree to check parent links separately from the requested cursor and the final reply.

[`client.trace_cursor`](https://github.com/makodb/mako/blob/fa08d58a93218d309d58ebb32e6ad60bb7db3d1c/spec/mongodb/8.0/rules.json#L4953), [`client.trace_siblings`](https://github.com/makodb/mako/blob/fa08d58a93218d309d58ebb32e6ad60bb7db3d1c/spec/mongodb/8.0/rules.json#L4952)

- `driver-helpers / trace_cursor / 1`
- `driver-helpers / trace_siblings / 1`

### Pool establishment and shutdown

The pool closure ordering applies to idle connections and separately to checked-out connections when returned.

Compare per-connection event order and close reason with zero and one held connection. Check the five-held control independently.

[`client.pool_lifetime_socket_idle`](https://github.com/makodb/mako/blob/fa08d58a93218d309d58ebb32e6ad60bb7db3d1c/spec/mongodb/8.0/rules.json#L5641), [`client.pool_lifetime_socket_one`](https://github.com/makodb/mako/blob/fa08d58a93218d309d58ebb32e6ad60bb7db3d1c/spec/mongodb/8.0/rules.json#L5642)

- `driver-helpers / pool_lifetime_socket_idle / 1`
- `driver-helpers / pool_lifetime_socket_one / 1`

### Trace exception types

Server codes on command spans differ from exception classes at the operation boundary. Network failures have no server code.

Compare each span with its own recorded exception category and the application error. Distinguish absent attributes from a wrong type.

[`client.trace_network`](https://github.com/makodb/mako/blob/fa08d58a93218d309d58ebb32e6ad60bb7db3d1c/spec/mongodb/8.0/rules.json#L4955), [`client.trace_server`](https://github.com/makodb/mako/blob/fa08d58a93218d309d58ebb32e6ad60bb7db3d1c/spec/mongodb/8.0/rules.json#L4956)

- `driver-helpers / trace_network / 1`
- `driver-helpers / trace_server / 1`

### Tracing and query text settings

Tracing activation and query text export have separate switches. The control client has an installed application tracer.

Compare environment-only, explicit client and disabled settings in new Java processes. Check span presence before checking payload visibility.

[`client.trace_on`](https://github.com/makodb/mako/blob/fa08d58a93218d309d58ebb32e6ad60bb7db3d1c/spec/mongodb/8.0/rules.json#L4947), [`client.trace_payload`](https://github.com/makodb/mako/blob/fa08d58a93218d309d58ebb32e6ad60bb7db3d1c/spec/mongodb/8.0/rules.json#L4949)

- `driver-helpers / trace_on / 1`
- `driver-helpers / trace_payload / 1`

### Authentication error on checkout

The authentication checkout case requires ordered pool-clear and close events in addition to an error.

Locate the earliest missing or reordered event. Preserve the checkout identity and separate connection-close reason from checkout failure.

[`client.fault_auth_checkout`](https://github.com/makodb/mako/blob/fa08d58a93218d309d58ebb32e6ad60bb7db3d1c/spec/mongodb/8.0/rules.json#L3031)

- `authentication-monitoring / auth-monitor-pool-clear-checkout-error / 1`

### Built-in OIDC providers with in-memory responses

The published Kubernetes selection algorithm gives the Azure file priority. The C release prediction on a separate client cannot give the PyMongo case credit.

With only synthetic files and no remote service, compare each variable alone with both together. Record the file category independently of the command status.

[`client.oidc_provider_both`](https://github.com/makodb/mako/blob/fa08d58a93218d309d58ebb32e6ad60bb7db3d1c/spec/mongodb/8.0/rules.json#L5847)

- `driver-helpers / oidc_provider_both / 1`

### DBRef database field present with null

A present null database is distinct from an absent database in the DBRef decoding rule.

Compare null, absent and string values with ordinary BSON decoding. Check whether both the resulting type and field presence survive.

[`client.dbref_null_db`](https://github.com/makodb/mako/blob/fa08d58a93218d309d58ebb32e6ad60bb7db3d1c/spec/mongodb/8.0/rules.json#L5001)

- `driver-helpers / dbref_null_db_1 / 1`

### Driver helper cloud precedence

When both cloud environments are present the handshake rule selects Vercel. The polling and application sockets each need a verdict.

Check provider, region and memory field presence on each private handshake, with single-provider controls. Use only synthetic environment inputs.

[`client.helper_environment_priority`](https://github.com/makodb/mako/blob/fa08d58a93218d309d58ebb32e6ad60bb7db3d1c/spec/mongodb/8.0/rules.json#L4862)

- `driver-helpers / helper_handshake_environment_priority / 1`

### Generic cursor command read preference

The string form of nearest is conditional on support for that spelling. The object form remains the transport control.

Distinguish local argument rejection from a changed outgoing preference. On a dispatched command check cursor continuation against the selected server.

[`client.command_cursor_nearest_string`](https://github.com/makodb/mako/blob/fa08d58a93218d309d58ebb32e6ad60bb7db3d1c/spec/mongodb/8.0/rules.json#L4995)

- `driver-helpers / generic_cursor_nearest_string / 1`

### Load-balanced service generation

A stale service generation and a handshake error have different implications for pool clearing.

Separate the two services and outstanding cursors. Check event order and service identity before assigning a generation mismatch.

[`client.fault_lb_generation`](https://github.com/makodb/mako/blob/fa08d58a93218d309d58ebb32e6ad60bb7db3d1c/spec/mongodb/8.0/rules.json#L3039)

- `balanced-pools / balanced-sdam-error-handling-2 / 1`

### Proxy client configuration and hello

Require the published successful client to reach the private server through the proxy, with the expected database endpoint in the command events.

Separate negotiation, forwarding and hello. Repeat the options form and its URI control in isolation, keeping the original selection distinct.

[`client.socks_hello`](https://github.com/makodb/mako/blob/fa08d58a93218d309d58ebb32e6ad60bb7db3d1c/spec/mongodb/8.0/rules.json#L4963)

- `driver-helpers / socks_9_options_clear / 1`

## Reproduction

Audit SHA-256 `c8db1616f69d91884d01cf859ce97e9bd29b6f31c66e8c0808e85625f77220f6`.
Run `tests/mongodb/contract/exception_report.py` with Python 3,
`--revision fa08d58a93` and the audit JSON path.
The [review notes](exception-notes.json) assign each active topic to one group.
A note supplies no verdict or rule credit.
