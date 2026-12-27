"""Independent, bounded partitions and explicit post-window ordering."""

from dataclasses import replace

from .aggregate_cases import published, run
from .array_cases import project
from .client import Client
from .terms import Contains, Elements, Kind, Millis, Number, Step, WindowExecution, ok, require


ENGINES = ("forceClassicEngine", "trySbeEngine")


def controlled(history, engine):
    """Verify both the configured engine and the plan for the exact window under test."""
    require(engine in ENGINES, "known window engine")
    insert, query, read = history.steps
    count = len(insert.request["documents"])
    body = dict(query.request)
    db = body.pop("$db")
    outputs = body["pipeline"][0]["$setWindowFields"]["output"]
    key = "internalQueryFrameworkControl"
    wire = ("wire.frame", "wire.body")
    setting = Step((*wire, "window.engine"), {"setParameter": 1, key: engine, "$db": "admin"}, ok())
    verify = Step((*wire, "window.engine"), {"getParameter": 1, key: 1, "$db": "admin"}, ok(**{key: engine}))
    if engine == "forceClassicEngine":
        names = Contains({k: Kind.DOCUMENT for k in outputs})
        exported = Contains({"$_internalSetWindowFields": Contains({"output": names}), "nReturned": Number(count, True)})
        plan = ok(stages=Elements(Kind.DOCUMENT, 1, some=exported))
    else:
        plan = ok(executionStats=Contains({"nReturned": Number(count, True),
                                           "executionStages": WindowExecution(count)}))
    explain = Step((*wire, "window.engine_plan"), {"explain": body, "verbosity": "executionStats", "$db": db}, plan)
    return replace(history, steps=(insert, setting, verify, explain, query, read))


def samples():
    return [{"_id": i, "part": part, "k": key, "v": v, "at": Millis(key * 1000)}
            for i, part, key, v in ((4, "a", 6, 4), (1, "a", 0, 2), (5, "b", 4, 10),
                                    (2, "a", 2, 6), (7, "c", 0, 8), (3, "b", 1, 2), (6, "a", 7, 6))]


def stage(output, sort=None, *, partition=True):
    spec = {"output": output}
    if partition:
        spec["partitionBy"] = "$part"
    if sort is not None:
        spec["sortBy"] = sort
    return {"$setWindowFields": spec}


def ordered(window):
    return [window, {"$sort": {"_id": 1}}]


def aggregates(bounds=None):
    items = {"n": {"$count": {}}, "total": {"$sum": "$v"}, "lo": {"$min": "$v"},
             "hi": {"$max": "$v"}, "mean": {"$avg": "$v"}, "set": {"$addToSet": "$v"}}
    if bounds:
        items.update({"first": {"$first": "$v"}, "last": {"$last": "$v"}, "all": {"$push": "$v"}})
        for member in items.values():
            member["window"] = bounds
    return items


def rolling():
    return ordered(stage(aggregates({"documents": [-1, 1]}), {"k": 1}))


def shifts():
    return ordered(stage({"pos": {"$documentNumber": {}},
                          "prev": {"$shift": {"output": "$v", "by": -1}},
                          "same": {"$shift": {"output": "$_id", "by": 0}},
                          "later": {"$shift": {"output": {"$multiply": ["$v", 2]}, "by": 2, "default": -1}}},
                         {"k": -1}))


def tie_rows():
    return [{"_id": i, "part": i // 4, "k": k, "v": i + 1}
            for i, k in enumerate([9, 7, 10, 9, 3, 5, 3, 4])]


def ranks(direction):
    return ordered(stage({"r": {"$rank": {}}, "dense": {"$denseRank": {}}}, {"k": direction}))


def ends(n, path):
    return {name: {"$" + name: {"n": n, "input": path}}
            for name in ("firstN", "lastN", "minN", "maxN")}


def ranked(direction):
    return {name: {"$" + name: {"sortBy": {"v": direction, "_id": 1}, "output": "$_id",
                                  **({"n": 2} if name.endswith("N") else {})}}
            for name in ("top", "bottom", "topN", "bottomN")}


def leaders(direction):
    output = {**ends(2, "$v"), **ranked(direction)}
    for fn in output.values():
        fn["window"] = {"documents": [-2, "current"]}
    return ordered(stage(output, {"k": 1}))


def selections():
    vectors = [{"_id": 1, "a": [8, None, -1, 4, 8, -1], "n": 2},
               {"_id": 2, "a": [None, 1, 4], "n": 5},
               {"_id": 3, "a": [5, 2, 3, None], "n": 1}]
    scalar = project(head={"$first": "$a"}, tail={"$last": "$a"})
    yield run("array_selections", vectors, [scalar, project(**ends("$n", "$a")), project(**ends(3, "$a"))])
    yield run("absent_array_ends", [{"_id": 1, "a": None}, {"_id": 2}], [scalar])
    for end in ("first", "last"):
        h = run("empty_array_" + end, [{"_id": 1, "a": []}], [project(result={"$" + end: "$a"})])
        yield published(h, "selection.empty", [{"_id": 1, "result": None}])
    bad = [project(result=op) for n, operand in [(0, "$a"), (-1, "$a"), (2, "$n")]
           for op in ends(n, operand).values()]
    yield run("bad_array_selections", vectors, bad)
    yield run("group_selections", samples(), [
        [{"$group": {"_id": "$part", **ranked(d), "low": {"$minN": {"n": 2, "input": "$v"}},
                     "high": {"$maxN": {"n": 2, "input": "$v"}}}}] for d in (1, -1)
    ])
    yield run("window_selections", samples(), [leaders(1), leaders(-1)])
    gaps = [{"_id": 1, "v": 3}, {"_id": 2, "v": None}, {"_id": 3}, {"_id": 4, "v": 2}]
    yield run("selection_gaps", gaps, [
        [{"$sort": {"_id": -1}}, {"$group": {"_id": None, **ends(3, "$v")}}],
        ordered(stage(ends(3, "$v"), {"_id": -1}, partition=False)),
    ])


def histories():
    yield run("window_documents", samples(), [
        rolling(), shifts(),
        ordered(stage(aggregates({"documents": ["unbounded", "current"]}), {"k": 1})),
        ordered(stage(aggregates({"documents": ["current", "unbounded"]}), {"k": -1})),
        ordered(stage(aggregates({"documents": [-4, -1]}), {"k": 1})),
        ordered(stage(aggregates({"documents": [1, 2]}), {"k": -1, "_id": 1})),
    ])
    yield run("window_default", samples(), [
        [stage(aggregates())], ordered(stage(aggregates(), partition=False)),
        [{"$match": {"_id": 99}}, stage(aggregates())],
    ])
    yield run("window_ranges", samples(), [
        ordered(stage(aggregates({"range": [-2, 1]}), {"k": 1})),
        ordered(stage(aggregates({"range": [-2, 1], "unit": "second"}), {"at": 1})),
        ordered(stage({"n": {"$count": {}, "window": {"range": [-1000, 0], "unit": "millisecond"}}},
                      {"at": 1})),
        ordered(stage({"total": {"$sum": "$v", "window": {"range": ["unbounded", "current"]}}},
                      {"k": 1})),
    ])
    yield run("window_ranks", tie_rows(), [
        ranks(1), ranks(-1),
        ordered(stage({"ties": {"$count": {}, "window": {"range": [0, 0]}}}, {"k": 1})),
    ])
    bounded = {"$sum": "$v", "window": {"documents": [0, 1]}}
    ranged = {"$sum": "$v", "window": {"range": [0, 2]}}
    invalid = [stage({"v1": bounded}), stage({"r": {"$rank": {}}}),
               stage({"v1": {"$sum": "$v", "window": {"documents": [-1, 1], "range": [-1, 1]}}}, {"k": 1}),
               stage({"v1": ranged}, {"k": -1}), stage({"v1": ranged}, {"k": 1, "_id": 1}),
               stage({"r": {"$rank": {}}}, {"k": 1, "_id": 1}),
               stage({"r": {"$rank": {}, "window": {"documents": [0, 2]}}}, {"k": 1}),
               stage({"x": {"$shift": {"output": "$v", "by": 1}, "window": {"documents": [0, 1]}}}, {"k": 1}),
               stage({"x": {"$shift": {"output": "$v", "by": 1, "default": "$k"}}}, {"k": 1}),
               stage({"x": {"$sum": "$v", "window": {"range": [-1.5, 0], "unit": "hour"}}}, {"at": 1})]
    yield run("invalid_windows", samples(), [[s] for s in invalid])
    yield from selections()


def clients():
    c = Client("windows")
    c.insert(samples(), many=True)
    c.aggregate(rolling(), batchSize=3)
    c.aggregate(shifts(), wrapped=True)
    c.aggregate(leaders(-1), batchSize=3)
    c.find({}, sort={"_id": 1})
    yield c.finish()
