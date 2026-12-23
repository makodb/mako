"""Remove a single secondary present on just one of two populated owners."""

from dataclasses import replace

from . import dedicated_auto, metadata_indexes, owner_indexes, owners, partitions, placement, replica, routing
from .model import Model
from .terms import Bag, Contains, History, IfPresent, Number, OneOf, ShardResult, ShardResults, SourceReview, Step
from .terms import fail, ok, require


SUITE = "index-cleanup"
DROP = "owner_index.partial"
ABSENT = "owner_index.absent"
LABEL, RANK, TTL = owner_indexes.LABEL, owner_indexes.RANK, owner_indexes.EXPIRY
CASES = {"name": RANK, "key": RANK, "ttl": TTL, "restart": RANK}


def missing():
    return Contains({**fail(27).fields, "codeName": "IndexNotFound"})


def reports(installed):
    # The owner that actually holds the secondary must remove it. An
    # IndexNotFound from that owner never explains a partial result.
    other, = set(owner_indexes.MEMBERS) - {installed}
    present = ShardResult(owner_indexes.MEMBERS[installed], ok(nIndexesWas=IfPresent(Number(3, True))))
    absent = ShardResult(owner_indexes.MEMBERS[other], missing())
    success = ok(raw=ShardResults((present,), excluded=(absent.member,)))
    partial = Contains({**missing().fields, "raw": ShardResults((present, absent))})
    return OneOf((success, partial))


def repeated():
    absent = tuple(ShardResult(host, missing()) for host in owner_indexes.MEMBERS.values())
    return Contains({**missing().fields, "raw": ShardResults(absent)})


def program(installed, case):
    require(installed in owner_indexes.MEMBERS and case in CASES, "one known partial index")
    name = "partial_index_" + installed + "_" + case
    m = Model(name, "items", "route_" + name)
    intervals = partitions.prepare(m, equality=True)
    chosen = CASES[case]
    catalogs = {}
    for shard in owner_indexes.MEMBERS:
        secondary = (LABEL, chosen) if shard == installed else (LABEL,)
        catalogs[shard] = (metadata_indexes.PRIMARY, *secondary)
        seed = {"createIndexes": m.collection, "indexes": [i.specification() for i in secondary], "$db": m.database}
        m.steps.append(metadata_indexes.member(shard, "seed", seed, ok()))

    def inconsistent():
        for shard, indexes in catalogs.items():
            query = {"listIndexes": m.collection, "cursor": {}, "$db": m.database}
            rows = Bag([dedicated_auto.ready_index(i) for i in indexes])
            result = placement.cursor(rows, m.database + "." + m.collection)
            m.steps.append(metadata_indexes.member(shard, "list", query, result))
        m.steps.append(metadata_indexes.diagnostic(m, catalogs))

    def reopen():
        for step in owners.reopen():
            m.steps.append(replace(step, preserve=("partitionId",) if step.reopen_before else ()))

    inconsistent()
    if case == "restart":
        reopen()
        inconsistent()
    selector = chosen.specification()["key"] if case == "key" else chosen.name
    request = {"dropIndexes": m.collection, "index": selector, "$db": m.database}
    m.steps.append(Step((*routing.WIRE, DROP), request, reports(installed),
                        review=SourceReview("owner_index.cleanup", ok())))
    owner_indexes.inspect(m, (LABEL,))
    if case == "restart":
        reopen()
        owner_indexes.inspect(m, (LABEL,))
    m.steps.append(Step((*routing.WIRE, ABSENT), request, repeated()))
    owner_indexes.inspect(m, (LABEL,))
    partitions.catalog(m, intervals)
    partitions.resident(m, intervals)
    partitions.issue(m, {"find": m.collection, "sort": {"_id": 1}}, merge=True)
    return History(name, m.finish().steps, replica.SHARDS)


def histories():
    return [program(member, case) for member in owner_indexes.MEMBERS for case in CASES if case != "restart"]


def recovery():
    return [program(member, "restart") for member in owner_indexes.MEMBERS]
