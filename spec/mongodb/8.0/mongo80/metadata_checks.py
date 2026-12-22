"""A bounded, immutable model of checkMetadataConsistency on one config shard."""

from dataclasses import dataclass

from .terms import Binary, BsonLimit, Contains, Kind, Number, require


MIN, MAX = BsonLimit.MIN_KEY, BsonLimit.MAX_KEY
MODELED = frozenset({
    "CollectionUUIDMismatch", "CorruptedChunkShardKey", "CorruptedZoneShardKey",
    "MissingLocalCollection", "MissingRoutingTable", "MissingShardKeyIndex",
    "RoutingTableMissingMaxKey", "RoutingTableMissingMinKey", "RoutingTableRangeGap",
    "RoutingTableRangeOverlap", "TrackedUnshardedCollectionHasInvalidKey",
    "TrackedUnshardedCollectionHasMultipleChunks", "ZonesRangeOverlap",
})
OPEN = frozenset({"CollectionOptionsMismatch", "HiddenShardedCollection", "InconsistentIndex",
                  "MisplacedCollection", "ShardMissingCollectionRoutingInfo"})


@dataclass(frozen=True)
class Span:
    low: int | BsonLimit
    high: int | BsonLimit
    field: str = "code"

    def bounds(self):
        return {"min": {self.field: self.low}, "max": {self.field: self.high}}


@dataclass(frozen=True)
class Catalog:
    namespace: str
    registered: Binary
    local: Binary | None
    chunks: tuple[Span, ...]
    zones: tuple[Span, ...] = ()
    field: str = "code"
    tracked: bool = False
    index_prefixes: tuple[str, ...] = ("_id", "code")


def rank(value):
    if value is MIN:
        return -(2**31) - 1
    if value is MAX:
        return 2**31
    require(type(value) is int and -(2**31) <= value < 2**31, "single integer range bound")
    return value


def findings(state):
    """Required findings in the selected domain. Do not assume cursor row order."""
    require(type(state) is Catalog and state.namespace.count(".") == 1 and all(state.namespace.split("."))
            and Kind.UUID.accepts(state.registered) and (state.local is None or Kind.UUID.accepts(state.local))
            and state.field in ("code", "_id", "name") and type(state.tracked) is bool
            and (not state.tracked or state.field in ("_id", "name")), "reviewed catalog snapshot")
    result = []
    key = {state.field: 1}

    def report(kind, **fields):
        require(kind in MODELED, "unknown metadata diagnostic")
        result.append(Contains({"type": kind, "description": Kind.NONEMPTY,
                                "details": Contains({"namespace": state.namespace, **fields})}))

    def inspect(rows, zones):
        ordered = sorted(rows, key=lambda x: rank(x.low))
        for span in ordered:
            require(rank(span.low) < rank(span.high), "positive-width range")
            if span.field != state.field:
                kind = "CorruptedZoneShardKey" if zones else "CorruptedChunkShardKey"
                report(kind, collectionUUID=state.registered, shardKeyPattern=key,
                       **{("zone" if zones else "chunk"): Contains(span.bounds())})
        # A malformed key has no order in the target domain. Still report
        # the shape defect and all independent collection-level findings.
        if not ordered or any(span.field != state.field for span in ordered):
            return
        require(len({row.low for row in ordered}) == len(ordered), "distinct starts")
        if not zones and ordered[0].low is not MIN:
            report("RoutingTableMissingMinKey", collectionUUID=state.registered,
                   globalMin={state.field: MIN}, minKeyObj=ordered[0].bounds()["min"])
        end = max(ordered, key=lambda row: rank(row.high))
        if not zones and end.high is not MAX:
            report("RoutingTableMissingMaxKey", collectionUUID=state.registered,
                   globalMax={state.field: MAX}, maxKeyObj=end.bounds()["max"])
        covering = ordered[0]
        for i, left in enumerate(ordered):
            if not zones and rank(left.low) > rank(covering.high):
                report("RoutingTableRangeGap", collectionUUID=state.registered,
                       chunkA=Contains(covering.bounds()), chunkB=Contains(left.bounds()))
            if rank(left.high) > rank(covering.high):
                covering = left
            for right in ordered[i + 1:]:
                if rank(right.low) >= rank(left.high):
                    break
                kind = "ZonesRangeOverlap" if zones else "RoutingTableRangeOverlap"
                prefix = "zone" if zones else "chunk"
                report(kind, collectionUUID=state.registered,
                       **{prefix + "A": Contains(left.bounds()), prefix + "B": Contains(right.bounds())})

    if state.tracked:
        if state.field == "name":
            report("TrackedUnshardedCollectionHasInvalidKey", uuid=state.registered, shardKey=key)
        if len(state.chunks) > 1:
            report("TrackedUnshardedCollectionHasMultipleChunks", uuid=state.registered,
                   numChunks=Number(len(state.chunks), True))
    elif not state.chunks:
        report("MissingRoutingTable", collectionUUID=state.registered)
    inspect(state.chunks, False)
    inspect(state.zones, True)
    if state.chunks:
        if state.local is None:
            report("MissingLocalCollection", uuid=state.registered, shard="config")
        else:
            if state.local != state.registered:
                report("CollectionUUIDMismatch", uuid=state.registered, localUUID=state.local, shard="config")
            if not state.tracked and state.field not in state.index_prefixes:
                report("MissingShardKeyIndex", shardKey=key, shard="config")
    return result


def healthy(namespace):
    # One symbolic equivalence class for catalog and local identity. The
    # placeholder never enters a wire request, predicate or stored document.
    identity = Binary(bytes(16), 4)
    return Catalog(namespace, identity, identity, (Span(MIN, MAX),))
