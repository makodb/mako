"""Scope of optional and omitted reply paths in the 8.0 interface.

Only a named success predicate can witness one of these cases. Each
entry points back to the rule and its citations. Counts of observed
presence in a validation run cannot change these requirements.
"""

from dataclasses import dataclass


@dataclass(frozen=True)
class Case:
    commands: tuple[str, ...]
    paths: tuple[str, ...]
    status: str
    rule: str
    condition: str
    limit: str
    source: str = "command"
    required_at: tuple[str, str] | None = None


def optional(commands, paths, rule, condition, limit, source="command", *, required_at=None):
    return Case(tuple(commands.split()), tuple(paths.split()), "conditional", rule, condition, limit,
                source, required_at)


def omitted(commands, paths, rule, condition, limit, source="command", *, required_at=None):
    return Case(tuple(commands.split()), tuple(paths.split()), "forbidden", rule, condition, limit, source,
                required_at)


def scopes():
    yield optional("create", "note", "idxreply.create",
                   "Ordinary and clustered catalog setup accepts an optional nonempty warning.",
                   "A repeated createIndexes message belongs to a different reply.")
    yield optional("drop", "info", "idxreply.drop",
                   "Drop a collection after rebuilding a secondary index. Check any supplemental message.",
                   "The mandatory wildcard dropIndexes message cannot establish presence here.")
    yield optional("dataSize", "estimate", "stats.estimate",
                   "Check any estimate flag against the selected size calculation on an indexed range.",
                   "The calculation is required even when the reply omits the flag.")
    yield optional("hello", "clientSupportsHello", "members.unconfigured",
                   "Send helloOk before replica initialization. Check the optional boolean capability.",
                   "The negotiated helloOk field on an initialized connection has a separate contract.")
    yield optional("hello", "isImplicitDefaultMajorityWC", "shared.server_role",
                   "Both one-voter shard members have an implicit majority default. Check true if advertised.",
                   "A one-voter candidate entering shard mode has a separate required check.",
                   required_at=("hello", "admit.hello"))
    yield omitted("hello", "cwwc", "members.greeting",
                  "A regular replica set member excludes this shard-only write concern field.",
                  "Require the persisted explicit concern on a converted shard before registration.",
                  required_at=("hello", "admit.hello"))
    yield optional("analyzeShardKey",
                   "readDistribution.numSingleShardReads readDistribution.numMultiShardReads "
                   "readDistribution.numScatterGatherReads writeDistribution.numSingleShardWrites "
                   "writeDistribution.numMultiShardWrites writeDistribution.numScatterGatherWrites "
                   "writeDistribution.numShardKeyUpdates writeDistribution.numSingleWritesWithoutShardKey "
                   "writeDistribution.numMultiWritesWithoutShardKey", "analysis.populated",
                   "Check each optional int64 numerator against four confirmed reads and four writes.",
                   "The sample sizes, percentages and range counts remain mandatory without the numerators.")
    yield omitted("analyzeShardKey", "keyCharacteristics.note", "analysis.direction",
                  "A complete ordered sample of a new collection has no orphan caveat.",
                  "Three retained copies across both donors require a separate interpretation note.",
                  required_at=("analyzeShardKey", "orphan.note"))
    yield optional("find getMore aggregate checkMetadataConsistency", "cursor.invalidated", "cursor.ordinary",
                   "For a successful ordinary page require false if the invalidation flag is present.",
                   "An error after killCursors cannot establish a successful page with this flag set.")
    yield optional("aggregate checkMetadataConsistency", "cursor.partialResultsReturned", "cursor.ordinary",
                   "A complete ordinary page has no missing shard results. Any flag must be false.",
                   "The partial find contract does not apply to this command.")
    yield omitted("find getMore aggregate checkMetadataConsistency", "cursor.$_wasStatementExecuted",
                  "cursor.ordinary", "An ordinary read excludes the internal retryable write marker.",
                  "The two-phase write protocol without a shard key has a different caller.")
    yield omitted("find checkMetadataConsistency", "cursors", "cursor.ordinary",
                  "The single cursor envelope excludes the entire exchange array.",
                  "Only an aggregation exchange checks separate consumer cursor documents.")
    yield omitted("find aggregate checkMetadataConsistency", "type vars", "cursor.ordinary",
                  "Ordinary single cursor responses omit supplemental variables and a discriminator.",
                  "This does not constrain a separate search service protocol.")
    yield omitted("checkMetadataConsistency", "cursor.atClusterTime cursor.metrics cursor.postBatchResumeToken",
                  "cursor.ordinary", "Check the ordinary catalog consistency cursor without extra metadata.",
                  "No snapshot selection, metrics request or resumable scan in this case.")
    yield optional("aggregate", "cursors[].cursor.invalidated cursors[].cursor.partialResultsReturned",
                   "cursor.distributed", "Require false for either flag on each complete exchange consumer.",
                   "No failed consumer or partial exchange is implied.")
    yield optional("aggregate", "cursors[].cursor.type", "cursor.distributed",
                   "Check the results discriminator on each document consumer if supplied.",
                   "Neither consumer requests search metadata.")
    yield omitted("aggregate",
                  "cursors[].cursor.$_wasStatementExecuted cursors[].cursor.atClusterTime "
                  "cursors[].cursor.metrics cursors[].cursor.postBatchResumeToken", "cursor.distributed",
                  "Both exchange consumers omit retry, snapshot, metrics and resume metadata.",
                  "Separate checks on ordinary cursors cannot establish optional consumer metadata.")
    yield omitted("listIndexes", "cursor.firstBatch[].ns", "catalog.indexes",
                  "The namespace belongs to the cursor. Flat ready index definitions omit the old field.",
                  "This check describes indexes created on the pinned release.")
    yield omitted("listIndexes", "cursor.firstBatch[].spec.ns", "idxreply.same",
                  "Build details wrap the same ready definition without a legacy namespace.",
                  "The outer cursor namespace is a separate required field.")
    for prefix in ("cursor.firstBatch[].", "cursor.firstBatch[].spec."):
        yield omitted("listIndexes", prefix + "dropDups", "stored.legacy",
                      "The unique index retry after duplicate removal strips the obsolete option.",
                      "This is an omission in the catalog even if the request accepts the option.")
        yield omitted("listIndexes", prefix + "bucketSize", "stored.retired",
                      "The rejected geoHaystack build leaves no bucket size on the surviving primary index.",
                      "This does not create a legacy index or read an upgraded catalog.")
    yield optional("buildInfo listDatabases", "lastCommittedOpTime", "shared.commit_position",
                   "Check the optional timestamp and term on an internal connection to the data shard.",
                   "The separate presence probe and the router omission check have distinct outcomes.", "generic")
    yield optional("find insert", "additionalParticipants", "participant.read_only",
                   "The internal single-participant transaction can report only an empty list.",
                   "A shard-side lookup which enlists another participant has a separate positive witness.",
                   "generic", required_at=("aggregate", "enlist.internal"))
    yield omitted("ping", "$configServerState $gleStats", "shared.external_time",
                  "An external router ping excludes both internal metadata objects.",
                  "No positive internal producer is established by non-forwarding.", "generic")
    yield optional("lockInfo", "lockInfo[].granted[].convertMode lockInfo[].pending[].convertMode",
                   "locks.queues", "Check the conversion mode or NONE on each entry that reports a conversion.",
                   "Holding a backup lock proves contention with a waiter. It does not force conversion.", "manual")


CASES = tuple(scopes())
