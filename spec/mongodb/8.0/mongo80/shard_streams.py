"""One targeted stream at a time, plus client restrictions on query settings."""

from dataclasses import replace

from . import owners, placement, range_cases, replica, routing, streams
from .model import Model
from .snapshot import majority
from .terms import OneOf, Step, fail, ok, require

SUITE = "shard-streams"
OPTION = "$_passthroughToShard"
CODES = (7746900, 7746901, 7923000, 7923001, 7708000, 7708001)


def reject(label, selector, stages, *codes):
    # Match the release fixture's sharded input. A missing namespace can
    # short-circuit an ordinary aggregation before the routing checks.
    p = placement.Placement("per_shard_" + label)
    p.shard()
    p.insert((1, 4))
    cmd = {"aggregate": p.c, "pipeline": stages, "cursor": {}, OPTION: selector, "$db": p.db}
    expected = fail(codes[0]) if len(codes) == 1 else OneOf(tuple(fail(c) for c in codes))
    p.m.steps.append(Step((*routing.WIRE, "target.invalid"), cmd, expected))
    return range_cases.finish(p)


def invalid():
    live = [{"$changeStream": {}}]
    target = {"shard": routing.SHARD}
    yield reject("missing", {}, live, 40414)
    yield reject("number", {"shard": 42}, live, 14)
    yield reject("unknown", {"shard": "absent"}, live, 70)
    yield reject("ordinary", target, [{"$match": {"v": 1}}], 6273801)
    yield reject("output", target, [*live, {"$out": "output"}], 6273802, 20)


def isolated(scope, target, *, suffix=""):
    require(scope in ("collection", "cluster") and target in (routing.SHARD, owners.SHARD), "known stream")
    label = "per_" + scope + "_" + target + suffix
    db = "route_" + label
    stream = streams.Stream(label, database=db, scope=scope)
    model = stream.model
    ns = db + "." + model.collection
    _, select = owners.assignment(db, routing.SHARD)
    model.steps.insert(0, select)
    model.steps.extend((routing.admin("chunk.quiesce", {"balancerStop": 1}, ok()),
                        routing.admin("partition.begin", {"shardCollection": ns, "key": {"_id": 1}}, ok()),
                        routing.admin("chunk.middle", {"split": ns, "middle": {"_id": 10}}, ok()),
                        routing.admin("target.split", {"moveChunk": ns, "to": owners.SHARD,
                                                       "find": {"_id": 10}, "_waitForDelete": True}, ok())))
    stream.open()
    opened = model.steps[-1]
    model.steps[-1] = replace(opened, rules=(*opened.rules, "target.watch"),
                              request={**opened.request, OPTION: {"shard": target}})
    # Only changes local to this cursor enter its event log. Both owners'
    # documents must still be visible to the final cluster-wide read.
    sign = 1 if target == owners.SHARD else -1
    for serial in 1, 2:
        stream.write("insert", 10 + serial * sign, {"v": serial})
        stream.next()
        outside = {"_id": 10 - serial * sign, "v": 10 * serial}
        majority(model, {"insert": model.collection, "documents": [outside]})
        stream.empty()
        seen = model.steps[-1]
        model.steps[-1] = replace(seen, rules=(*seen.rules, "target.excluded"))
    stream.close()
    return replace(stream.finish(), profile=replica.SHARDS)


def paired():
    return [isolated(scope, target) for scope in ("collection", "cluster") for target in (routing.SHARD, owners.SHARD)]


def validation(route, command):
    name = "per_settings_" + command + ("_router" if route else "_direct")
    m = Model(name, "items", "catalog_" + name)
    m.issue({"insert": m.collection, "documents": [{"_id": 1, "a": 3}]})
    key = {"a": 1}
    m.issue({"createIndexes": m.collection, "indexes": [{"key": key, "name": "a_1"}]})
    query = {"a": 3}
    cmd = {"find": {"find": m.collection, "filter": query},
           "distinct": {"distinct": m.collection, "key": "a", "query": query},
           "aggregate": {"aggregate": m.collection, "pipeline": [{"$match": query}], "cursor": {}}}[command]
    hints = {"indexHints": {"ns": {"db": m.database, "coll": m.collection}, "allowedIndexes": [key]}}
    for fields in (hints, {"queryFramework": "classic"}, {"reject": True}, {**hints, "comment": "fixture"}):
        body = {**cmd, "querySettings": fields, "$db": m.database}
        m.steps.append(Step((*routing.WIRE, "target.settings"), body, OneOf(tuple(fail(c) for c in CODES))))
        m.issue(cmd)
    return replace(m.finish(), profile=replica.ROUTER if route else "standalone")


def histories():
    yield from invalid()
    yield from paired()
    for route in False, True:
        for command in "find", "distinct", "aggregate":
            yield validation(route, command)
