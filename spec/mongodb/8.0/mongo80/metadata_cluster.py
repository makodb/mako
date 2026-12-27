"""Cross-shard diagnostics on small snapshots of ordinary collections."""

from dataclasses import dataclass

from .terms import Bag, Binary, Contains, Kind, Number, require


MODELED = frozenset({"HiddenShardedCollection", "MisplacedCollection", "ShardMissingCollectionRoutingInfo",
                     "CollectionOptionsMismatch", "InconsistentIndex"})


@dataclass(frozen=True)
class Index:
    name: str
    field: str
    seconds: int | None = None

    def __post_init__(self):
        require(Kind.NONEMPTY.accepts(self.name) and Kind.NONEMPTY.accepts(self.field)
                and (self.seconds is None or type(self.seconds) is int and 0 <= self.seconds < 2**31),
                "ordinary ascending index with optional TTL")

    def specification(self):
        spec = {"name": self.name, "key": {self.field: 1}}
        if self.seconds is not None:
            spec["expireAfterSeconds"] = self.seconds
        return spec


@dataclass(frozen=True)
class Owner:
    shard: str
    local: Binary
    indexes: tuple[Index, ...] = ()
    routing: bool = True
    capped: bool = False


@dataclass(frozen=True)
class Catalog:
    namespace: str
    primary: str | None
    owners: tuple[Owner, ...]
    # Only sharded collections have a shard key in this model.
    sharded: Binary | None = None
    field: str = "_id"
    moved_to: str | None = None
    config_capped: bool | None = None


def inconsistent_indexes(owners):
    """One finding per name in the union of the chunk owners' indexes."""
    catalogs = {}
    for owner in owners:
        indexes = {index.name: index for index in owner.indexes}
        require(len(indexes) == len(owner.indexes), "one definition per index name on a shard")
        catalogs[owner.shard] = indexes
    names = {name for indexes in catalogs.values() for name in indexes}
    for name in sorted(names):
        present = [indexes[name] for indexes in catalogs.values() if name in indexes]
        absent = [shard for shard, indexes in catalogs.items() if name not in indexes]
        require(len({index.field for index in present}) == 1, "same single ascending key")
        choices = {index.seconds for index in present}
        if not absent and len(choices) == 1:
            continue
        props = []
        if len(choices) > 1:
            require(None not in choices, "TTL values present on all copies of this index")
            props = [{"k": "expireAfterSeconds", "v": Number(s, True)} for s in sorted(choices)]
        yield Contains({"indexName": name, "missingFromShards": Bag(absent), "inconsistentProperties": Bag(props)})


def findings(state, *, check_indexes=False):
    require(type(state) is Catalog and type(state.namespace) is str and state.namespace.count(".") == 1
            and all(state.namespace.split(".")) and type(check_indexes) is bool
            and (state.primary is None or Kind.NONEMPTY.accepts(state.primary))
            and type(state.owners) is tuple and state.owners, "one ordinary namespace and its physical owners")
    for owner in state.owners:
        require(type(owner) is Owner and Kind.NONEMPTY.accepts(owner.shard) and Kind.UUID.accepts(owner.local)
                and type(owner.routing) is type(owner.capped) is bool and type(owner.indexes) is tuple
                and all(type(i) is Index for i in owner.indexes), "reviewed local metadata")
    names = {owner.shard for owner in state.owners}
    require(len(names) == len(state.owners), "one entry per shard")
    result = []

    def report(kind, **fields):
        require(kind in MODELED, "reviewed multi-shard condition")
        result.append(Contains({"type": kind, "description": Kind.NONEMPTY,
                                "details": Contains({"namespace": state.namespace, **fields})}))

    if state.sharded is None:
        require(len(names) == 1 and state.primary and state.config_capped is None
                and (state.moved_to is None or state.moved_to in names), "one unsharded copy")
        owner, = state.owners
        if owner.shard != state.primary and state.moved_to is None:
            report("MisplacedCollection", shard=owner.shard, localUUID=owner.local)
        return result

    require(Kind.UUID.accepts(state.sharded) and all(o.local == state.sharded for o in state.owners)
            and Kind.NONEMPTY.accepts(state.field) and state.moved_to is None, "shared collection identity")
    if state.primary is None:
        report("HiddenShardedCollection", collection=Contains({"_id": state.namespace,
               "uuid": state.sharded, "key": {state.field: 1}}))
    options = {}
    for owner in state.owners:
        if not owner.routing:
            report("ShardMissingCollectionRoutingInfo", collectionUUID=state.sharded, shard=owner.shard)
        options.setdefault(owner.capped, []).append(owner.shard)
    if state.config_capped is not None:
        require(type(state.config_capped) is bool and "config" not in names, "separate config catalog")
        options.setdefault(state.config_capped, []).append("config")
    if len(options) > 1:
        groups = [{"options": {"capped": value}, "shards": Bag(shards)} for value, shards in options.items()]
        report("CollectionOptionsMismatch", options=Bag(groups))
    if check_indexes:
        for info in inconsistent_indexes(state.owners):
            report("InconsistentIndex", info=info)
    return result
