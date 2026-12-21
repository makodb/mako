"""Independent, bounded partitions and explicit post-window ordering."""

from .aggregate_cases import run
from .client import Client
from .terms import Millis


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


def clients():
    c = Client("windows")
    c.insert(samples(), many=True)
    c.aggregate(rolling(), batchSize=3)
    c.aggregate(shifts(), wrapped=True)
    c.find({}, sort={"_id": 1})
    yield c.finish()
