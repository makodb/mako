"""Drive documented operator inputs through the public collection API."""

from dataclasses import replace

from .client import Client, simple_commands
from .locks import admin
from .plan_cache import Cache
from .terms import Contains, Long, NamespaceIn, ok, require


# Explicitly select read-only histories. New writes or unsupported controls
# must get their own transitions before entering this driver profile.
PIPELINES = (
    "boolean", "conditional", "powers", "array_selections", "transform",
    "array_null", "object_types", "scope", "object_merge", "promotion",
    "array_ops", "ascii_legacy", "truth_values", "numeric_casts",
    "objectid_cast", "sequence", "totals", "group_selections", "window_ranks",
)


def pipelines(histories):
    """Share input syntax only. Recompute every cursor from the client's state."""
    selected = {"aggregate-" + name for name in PIPELINES}
    found = set()
    for h in histories:
        if h.name not in selected:
            continue
        require(h.name not in found and h.profile == "standalone", "unique local pipeline workload")
        found.add(h.name)
        seed, *queries, read = h.steps
        collection = seed.request.get("insert")
        require(collection and queries and seed.sequence in (None, "documents")
                and set(seed.request) == {"insert", "documents", "$db"}
                and read.request == {"find": collection, "sort": {"_id": 1}, "$db": "contract"}
                and all(s.request["$db"] == "contract" and not (
                    s.flags or s.pending or s.review or s.reopen_before or s.start_before or s.on_member
                ) for s in h.steps), "single collection, ordinary input and sorted readback")
        client = Client("operator_" + h.name.removeprefix("aggregate-"))
        client.insert(seed.request["documents"], many=True)
        for step in queries:
            cmd = step.request
            require(not step.sequence and cmd.get("aggregate") == collection and cmd.get("cursor") == {}
                    and "pipeline" in cmd and not set(cmd) - {"aggregate", "cursor", "pipeline", "$db", "let"},
                    "ordinary read pipeline with optional command variables")
            opts = {"let": cmd["let"]} if "let" in cmd else {}
            for wrapped in (False, True):
                client.aggregate(cmd["pipeline"], wrapped=wrapped, **opts)
                call = client.calls[-1]
                client.calls[-1] = replace(call, rules=(*call.rules, "client.operator_pipeline"))
        client.find({}, sort={"_id": 1})
        yield client.finish()
    require(found == selected, "all declared operator inputs are present")


def selectors(histories):
    selected = {"select-" + name for name in ("absence", "numeric", "array", "nested", "logic")}
    for h in histories:
        if h.name not in selected:
            continue
        selected.remove(h.name)
        seed, *queries = h.steps
        collection = seed.request["insert"]
        client = Client("operator_" + h.name.removeprefix("select-"))
        client.insert(seed.request["documents"], many=True)
        for step in queries:
            cmd = step.request
            require(set(cmd) == {"find", "filter", "sort", "projection", "$db"}
                    and cmd["find"] == collection and cmd["$db"] == "contract"
                    and cmd["sort"] == {"_id": 1} and cmd["projection"] == {"_id": 1},
                    "ascending identity projection")
            client.find(cmd["filter"], sort=cmd["sort"], projection=cmd["projection"])
        yield client.finish()
    require(not selected, "all declared filter workloads are present")


def modifiers():
    c = Client("operator_modifiers")
    c.insert([{"_id": 1, "v": 4, "tag": "a"}, {"_id": 2, "v": -2, "tag": "b"}], many=True)
    for modification in (
        {"$min": {"v": 2}, "$max": {"n": 3}},
        {"$mul": {"v": 4, "added": 7}},
        {"$bit": {"n": {"xor": 1}}},
        {"$rename": {"tag": "previous"}},
        {"$unset": {"previous": 1}},
        [{"$set": {"tmp": "$v"}}, {"$unset": "v"}],
        [{"$replaceRoot": {"newRoot": {"_id": "$_id", "x": "$tmp"}}}],
        [{"$replaceWith": {"_id": "$_id", "v": "$x"}}],
    ):
        c.update({}, modification, many=True)
        c.find({}, sort={"_id": 1})
    for first in (11, 12):
        c.update({"_id": 3}, {"$setOnInsert": {"first": first}, "$inc": {"visits": 1}}, upsert=True)
        c.find({}, sort={"_id": 1})
    return c.finish()


def arrays():
    c = Client("operator_edits")
    c.insert([{"_id": 1, "a": [1, 3, 3]}, {"_id": 2, "a": [4]}], many=True)
    c.update({"a": 3}, {"$set": {"a.$": 8}})
    c.find({}, sort={"_id": 1})
    c.update({}, {"$inc": {"a.$[]": 1}}, many=True)
    c.find({}, sort={"_id": 1})
    for many in (False, True):
        c.update({} if many else {"_id": 1}, {"$inc": {"a.$[n]": -1}},
                 many=many, array_filters=[{"n": {"$gte": 5}}])
        c.find({}, sort={"_id": 1})
    for modification in (
        {"$push": {"a": {"$slice": -4, "$sort": 1, "$position": 1, "$each": [6, 2, 5]}}},
        {"$push": {"a": {"$position": 1, "$each": [2, 1]}}},
        {"$pop": {"a": -1}}, {"$pop": {"a": 1}},
        {"$pull": {"a": {"$gt": 4}}}, {"$pullAll": {"a": [1, 4]}},
        # A singleton result fixes no storage order for distinct additions.
        {"$addToSet": {"tags": {"$each": ["a", "a"]}}},
        {"$addToSet": {"tags": "a"}},
    ):
        c.update({"_id": 1}, modification)
        c.find({}, sort={"_id": 1})
    return c.finish()


def diagnostics():
    cache = Cache("operator")
    cache.empty()
    seed = cache.model.steps[0]
    tag = "operator-private-seed"
    cache.model.steps[0] = replace(seed, request={**seed.request, "comment": tag})
    match = {"ns": cache.model.database + "." + cache.collection, "op": "insert", "command.comment": tag}
    stages = [{"$currentOp": {"allUsers": False, "idleConnections": False}}, {"$match": match}]
    # The single tagged insert has already returned. Only its absence is observable.
    cursor = Contains({"id": Long(0), "ns": NamespaceIn("admin"), "firstBatch": []})
    completed = admin("client.operator_stats", {"aggregate": 1, "pipeline": stages, "cursor": {}},
                      ok(cursor=cursor))
    return simple_commands("operator_diagnostics", "client.operator_stats", (*cache.finish().steps, completed))


def collections(histories):
    yield from selectors(histories)
    yield modifiers()
    yield arrays()
    yield diagnostics()
