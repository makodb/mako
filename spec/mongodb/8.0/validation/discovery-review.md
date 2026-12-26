# Source review of 32 rules with no passing check

At [`7d8cd2afcc`](discovery-checkpoint.md), 221 of 5,197 rules had no
passing check. The [rule index](discovery-rules.md) links 155 directly
to a decision and another 34 by reference. This review covers all
32 in the [remaining group](discovery-rules.md#no-passing-check-no-decision-link).
Each rule name below links to the original obligation and its sources.

| Where the check runs | Rules | Missed rule checks | Distinct positions |
|---|---:|---:|---:|
| MongoDB deployment and C application calls | 11 | 16 | 15 |
| Private libmongoc and libbson programs | 4 | 20 | 20 |
| Additional language drivers against MongoDB | 17 | 28 | 28 |
| Total | 32 | 64 | 63 |

The two rotation rules share a position. The table covers only the
specified group. Other rules can apply at the same position. No
verdict at the original revision changes. Later tests below are
focused runs. A successful prediction about what an operation did
does not settle whether the input was valid.

## Commands and state

### Stable API

[`api.primary`](https://github.com/makodb/mako/blob/7d8cd2afcc647802406dd3125ead0b2132ba2538/spec/mongodb/8.0/rules.json#L3196) and [`api.unchanged`](https://github.com/makodb/mako/blob/7d8cd2afcc647802406dd3125ead0b2132ba2538/spec/mongodb/8.0/rules.json#L3197). The 8.0 command list, declaration
and advertised versions all support rejection of strict `movePrimary`.
Keep error 323 and the original assignment as the primary predictions.
The raw command succeeded and the subsequent read found east.

[Four new pairs of C clients](../interface.md#strict-api-and-database-ownership)
at [`37ea9613da`](https://github.com/makodb/mako/commit/37ea9613da)
separate option transmission from enforcement. On the same client,
strict `enableSharding` failed with 323 and strict `movePrimary`
succeeded. A second unversioned client confirmed east before the
control. This held with and without deprecation errors enabled. The
strict API membership conflict remains open.

### Delete limits

[`option.limit_binary`](https://github.com/makodb/mako/blob/7d8cd2afcc647802406dd3125ead0b2132ba2538/spec/mongodb/8.0/rules.json#L3966). The command requires integer zero or one.
The release parser cases do not explicitly decide generic binary.
Keep the rejection inferred from the manual. At
[`99eacf6ce3`](https://github.com/makodb/mako/commit/99eacf6ce3),
the wire and C cases both reported one deletion, returned the exact
other row and reported zero deletions on retry. The six separate
execution checks matched. The legal zero and one controls agree
because the selector matches a unique identifier. No limit conversion
can be inferred from this case.

### File rotation

[`option.rotation_comment`](https://github.com/makodb/mako/blob/7d8cd2afcc647802406dd3125ead0b2132ba2538/spec/mongodb/8.0/rules.json#L4079) and [`option.rotation_files`](https://github.com/makodb/mako/blob/7d8cd2afcc647802406dd3125ead0b2132ba2538/spec/mongodb/8.0/rules.json#L4080). The command
page specifies a string. Preserve rejection and both file conditions.
The generic argument declaration permits every BSON type. The
[binary comment](../interface.md#bson-comments-during-file-rotation)
matched this second reading and changed the log. At
[`5d2252493e`](https://github.com/makodb/mako/commit/5d2252493e),
40 C steps checked typed comments in the log and global buffer under
full sampling. Four missing comment markers at default settings
remain a distinct issue.

### Backup and current operations

[`backup.field_type`](https://github.com/makodb/mako/blob/7d8cd2afcc647802406dd3125ead0b2132ba2538/spec/mongodb/8.0/rules.json#L3700), [`backup.syntax_type`](https://github.com/makodb/mako/blob/7d8cd2afcc647802406dd3125ead0b2132ba2538/spec/mongodb/8.0/rules.json#L3701) and [`client.backup_type`](https://github.com/makodb/mako/blob/7d8cd2afcc647802406dd3125ead0b2132ba2538/spec/mongodb/8.0/rules.json#L3710).
The field table and syntax use different timeout names. Both prescribe
an integer, so both string requests require rejection. Both wire and
C requests succeeded. A returned lock count on an idle server can
prove acquisition but says nothing about which duration applies.

[`backup.option_type`](https://github.com/makodb/mako/blob/7d8cd2afcc647802406dd3125ead0b2132ba2538/spec/mongodb/8.0/rules.json#L4024). Check binary in place of the lock flag, the
field-table timeout, `$all` or `$ownOps`. Preserve all four typed
rejections. Each private server accepted the value. The enabled
controls check a lock depth of one, a nonempty inventory or an empty
namespace filter result. Only the separate [account cases](../mongo80/operation_access.py)
exercise access rights.

[`backup.wait`](https://github.com/makodb/mako/blob/7d8cd2afcc647802406dd3125ead0b2132ba2538/spec/mongodb/8.0/rules.json#L3702) and [`backup.syntax_wait`](https://github.com/makodb/mako/blob/7d8cd2afcc647802406dd3125ead0b2132ba2538/spec/mongodb/8.0/rules.json#L4023). For both spellings the
250 ms acquire produced no reply during the ten-second observation
while a prepared write held the conflicting lock. Keep the required
failed reply. The syntax case borrows the unit and behavior from the
field table. A transport deadline alone cannot establish a server
timeout.

At [`4804ea0257`](https://github.com/makodb/mako/commit/4804ea0257),
all twelve separate lock and inventory predicates matched. All 26
access checks passed. On three more deployments the lock request
omitted the timeout or supplied the documented 90,000 ms under
either spelling. None replied within 120 seconds. On all five
missed deadlines, the [pre-abort check](../interface.md#backup-lock-timeout-profiles)
found one backup worker still waiting for a lock. This establishes
the wait in the prepared-write scenario. Other sources of lock
contention remain untested by these five schedules.

## Private C release checks

[`client.sdam_disconnect`](https://github.com/makodb/mako/blob/7d8cd2afcc647802406dd3125ead0b2132ba2538/spec/mongodb/8.0/rules.json#L5082) and [`client.sdam_stale_primary`](https://github.com/makodb/mako/blob/7d8cd2afcc647802406dd3125ead0b2132ba2538/spec/mongodb/8.0/rules.json#L5067). One
monitor disconnect retained the old topology version. Fifteen
stale or replaced primary cases missed the specified diagnostic.
The [release-specific checks](../interface.md#token-and-diagnostic-differences)
preserve the inputs and check the C token or exact diagnostic.
Their [paired results](discovery-private.md) passed. The original
driver requirements remain independent.

[`client.ejson_overflow`](https://github.com/makodb/mako/blob/7d8cd2afcc647802406dd3125ead0b2132ba2538/spec/mongodb/8.0/rules.json#L5021) and [`client.ejson_read_depth`](https://github.com/makodb/mako/blob/7d8cd2afcc647802406dd3125ead0b2132ba2538/spec/mongodb/8.0/rules.json#L5025). The public
numeric reading predicts binary64 outside signed 64-bit range.
The nesting recommendation is weaker than a required minimum.
The [release reader](../interface.md#dbrefs-and-extended-json)
rejects both integers and both deep objects. At
[`5a5406b645`](https://github.com/makodb/mako/commit/5a5406b645),
the four independent diagnostic checks matched. Preserve the
difference between a recommendation and a mandatory parse result.

## Additional driver observations

The [pinned observers](../origins.json) supply evidence when a C API
does not expose the relevant result. Keep observer-specific findings
separate from server command semantics. The observations in this
section refer to the original revision.

### Arguments, decoding and first contact

* [`client.command_cursor_nearest_string`](https://github.com/makodb/mako/blob/7d8cd2afcc647802406dd3125ead0b2132ba2538/spec/mongodb/8.0/rules.json#L4995). The optional Node.js 7.1.0
  cursor helper omitted the initial read preference when passed a
  string. Its [object control](../interface.md#generic-commands-and-cursors)
  passed. Keep the equivalence requirement conditional on accepting
  both forms. The C constructor starts with a reply and cannot test
  this helper's initial server selection.
* [`client.dbref_null_db`](https://github.com/makodb/mako/blob/7d8cd2afcc647802406dd3125ead0b2132ba2538/spec/mongodb/8.0/rules.json#L5001). A present `$db` must be a string.
  PyMongo 4.20.3 produced a typed DBRef for BSON null. Keep
  the ordinary-document prediction for implicit decoding.
  [C validation flags](../interface.md#dbrefs-and-extended-json)
  address a different question about BSON keys.
* [`client.helper_environment_priority`](https://github.com/makodb/mako/blob/7d8cd2afcc647802406dd3125ead0b2132ba2538/spec/mongodb/8.0/rules.json#L4862). The first PyMongo handshake
  missed the Vercel prediction with AWS and Vercel both present.
  The [explicit precedence clause](../interface.md#client-environment-on-the-first-handshake)
  controls. A successful hello alone cannot verify environment metadata.
* [`client.oidc_human_uri`](https://github.com/makodb/mako/blob/7d8cd2afcc647802406dd3125ead0b2132ba2538/spec/mongodb/8.0/rules.json#L4939). Both local human callback configuration
  variants missed the required rejection of `ALLOWED_HOSTS` in a URI.
  The [URI-only case](../mongo80/oidc_human.py) specifically requires
  identification of that setting. An unrelated configuration error
  is insufficient. The audit withholds account payloads. It does
  not establish that a connection or credential exchange occurred.

### Checkout and time limits

The following observations use PyMongo. [Deadline checks](../interface.md#client-side-deadlines-across-batches)
keep elapsed time, event counts and the application outcome separate.

* [`client.fault_auth_checkout`](https://github.com/makodb/mako/blob/7d8cd2afcc647802406dd3125ead0b2132ba2538/spec/mongodb/8.0/rules.json#L3031). Checkout started, the connection
  closed, then the pool cleared. The ordered assertion requires
  clearing before closing. Keep the published order. The C pool
  does not expose an equivalent checkout failure event.
* [`client.fault_timeout_background`](https://github.com/makodb/mako/blob/7d8cd2afcc647802406dd3125ead0b2132ba2538/spec/mongodb/8.0/rules.json#L4879). The delay fired once. Creation
  was observed, with no corresponding close in the required window.
  The separate refresh case saw both creation and readiness.
* [`client.fault_timeout_handshake_selection`](https://github.com/makodb/mako/blob/7d8cd2afcc647802406dd3125ead0b2132ba2538/spec/mongodb/8.0/rules.json#L4881). Both calls timed out
  and both controls fired. The measured intervals were 21,828 and
  16,947 microseconds, both above the test bound of 15,000.
* [`client.timeout_no_server`](https://github.com/makodb/mako/blob/7d8cd2afcc647802406dd3125ead0b2132ba2538/spec/mongodb/8.0/rules.json#L4882). All four unavailable-seed cases raised
  a selection timeout without starting a ping. The control ping
  succeeded. They took 500,429–500,607 microseconds against the
  same 15,000 microsecond bound.
* [`client.timeout_grid_lifetime`](https://github.com/makodb/mako/blob/7d8cd2afcc647802406dd3125ead0b2132ba2538/spec/mongodb/8.0/rules.json#L4889). After at least 225 ms idle with a
  150 ms stream budget, close, abort and read all succeeded. Retain
  the lifetime prediction from stream construction. The separate
  delayed-operation cases do not measure idle time.
* [`client.timeout_stream_await`](https://github.com/makodb/mako/blob/7d8cd2afcc647802406dd3125ead0b2132ba2538/spec/mongodb/8.0/rules.json#L4891). Both replica and router cases
  issued an aggregate for equality and for a larger await limit.
  All four missed the required local validation error.
* [`client.timeout_stream_block`](https://github.com/makodb/mako/blob/7d8cd2afcc647802406dd3125ead0b2132ba2538/spec/mongodb/8.0/rules.json#L4890). Both blocking reads timed out.
  Each showed one getMore and one delay entry. The published
  [change stream schedule](../mongo80/timeout_streams.py) requires
  two. An elapsed-time pass cannot replace that sequence.

### Tracing

The [Java 5.17.0 observer](../interface.md#opentelemetry-client-examples)
checks relationships in in-memory traces. The pinned C driver exposes
no matching tracing interface. Its event and logging checks therefore
supply no verdict on these six requirements.

* [`client.trace_on`](https://github.com/makodb/mako/blob/7d8cd2afcc647802406dd3125ead0b2132ba2538/spec/mongodb/8.0/rules.json#L4947) and [`client.trace_payload`](https://github.com/makodb/mako/blob/7d8cd2afcc647802406dd3125ead0b2132ba2538/spec/mongodb/8.0/rules.json#L4949). The language setting
  alone did not establish tracer activation or command text capture.
  Keep explicit registration and explicit payload controls separate.
* [`client.trace_cursor`](https://github.com/makodb/mako/blob/7d8cd2afcc647802406dd3125ead0b2132ba2538/spec/mongodb/8.0/rules.json#L4953) and [`client.trace_siblings`](https://github.com/makodb/mako/blob/7d8cd2afcc647802406dd3125ead0b2132ba2538/spec/mongodb/8.0/rules.json#L4952). The operation
  cursor attribute missed the sent cursor ID check. The transaction
  case missed the sibling relationship. Successful cursor iteration
  cannot establish either span property.
* [`client.trace_network`](https://github.com/makodb/mako/blob/7d8cd2afcc647802406dd3125ead0b2132ba2538/spec/mongodb/8.0/rules.json#L4955) and [`client.trace_server`](https://github.com/makodb/mako/blob/7d8cd2afcc647802406dd3125ead0b2132ba2538/spec/mongodb/8.0/rules.json#L4956). The network
  command and server-error operation respectively missed their
  exception-type checks. Keep each layer's expected exception type
  distinct from the server response code.
