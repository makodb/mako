"""Differential windows with ties, implicit bounds and multiple output expressions."""
from bson import Decimal128, Int64

from aggregation_replay import aggregate, capture_pipeline, compare_pipeline

ROWS = [
    {"_id": 1, "p": "a", "k": 1, "v": 1},
    {"_id": 2, "p": "a"},
    {"_id": 3, "p": "a", "k": 1, "v": 3},
    {"_id": 4, "p": "b", "k": None},
    {"_id": 5, "p": "b", "k": 2, "v": 7},
    {"_id": 6, "p": "b", "k": 2.0, "v": None},
    {"_id": 7, "p": "b", "k": Int64(2), "v": Decimal128("8.5")},
]
RANKS = ("$rank", "$denseRank", "$documentNumber")
SORT = {"sortBy": {"_id": 1}}


def window(spec, batch=101, rows=ROWS, tail=(), **options):
    return aggregate([{"$documents": rows}, {"$setWindowFields": spec}, *tail], batch, 1, **options)


def cases():
    for i, spec in enumerate([
        None, 1, [], "bad", {}, {"extra": 1}, {"sortBy": 0}, {"output": {}},
        *[{"output": v} for v in (None, 1, [])],
        *[{"output": {"r": v}} for v in (None, 1, {}, {"unknown": 1}, {"$bad": 1}, {"window": {}})],
        {"output": {}, "partitionByFields": ["p"]},
        {"output": {}, "partitionBy": {"$bad": 1}},
    ]):
        yield f"parse-{i}", window(spec), []
    for op in (*RANKS, "$locf", "$linearFill"):
        arg = {} if op in RANKS else "$v"
        function = {op: arg}
        for i, spec in enumerate([
            {op: None}, {op: 1}, {op: {"extra": 1}}, {op: []}, {op: {"$bad": 1}},
            {**function, "window": {"documents": ["unbounded", "current"]}},
            {**function, "extra": 1}, {**function, "$sum": 1},
        ]):
            yield f"{op}-arguments-{i}", window({**SORT, "output": {"r": spec}}), []
        for i, sort in enumerate(({}, SORT, {"sortBy": {"k": 1}}, {"sortBy": {"k": -1}},
                                  {"sortBy": {}}, {"sortBy": {"k": 1, "_id": 1}})):
            for j, part in enumerate(({}, {"partitionBy": "$p"}, {"partitionBy": "$k"},
                                      {"partitionBy": {"key": "$p"}}, {"partitionBy": 1})):
                spec = {**part, **sort, "output": {"r": function}}
                yield f"{op}-order-{i}-{j}", window(spec, (i + j) % 3), []
        spec = {**SORT, "output": {"r": function}}
        yield f"{op}-strict", window(spec, 1, apiVersion="1", apiStrict=True), []
        yield f"{op}-collection", aggregate([{"$setWindowFields": spec}], 1), []
        yield f"{op}-facet", aggregate([{"$facet": {"rows": [{"$setWindowFields": spec}]}}]), []
        for i, tail in enumerate([[{"$skip": 1}, {"$limit": 2}], [{"$count": "total"}],
                                  [{"$match": {"r": {"$gte": 2}}}, {"$project": {"r": 1}}]]):
            yield f"{op}-tail-{i}", window(spec, 1, tail=tail), []
    ranks = {"pos": {"$documentNumber": {}}, "rank": {"$rank": {}}, "dense": {"$denseRank": {}}}
    for i, output in enumerate([
        ranks, {**ranks, "v": {"$locf": "$v"}},
        {"after": {"$linearFill": "$v"}, "before": {"$locf": "$v"}, **ranks},
        {"a.b": {"$locf": {"$multiply": [2, "$v"]}}, "x": {"$rank": {}}},
        {"v": {"$rank": {}}, "original": {"$locf": "$v"}},
        {"_id": {"$denseRank": {}}, "keep": {"$linearFill": "$_id"}},
    ]):
        for j, sort in enumerate([{"_id": 1}, {"_id": -1}, {"k": 1}]):
            spec = {"sortBy": sort, "output": output}
            yield f"mixed-{i}-{j}", window(spec, 1), []
    for i, keys in enumerate([[1, 1, 3, 3, 3, 5], [False, None, 1, "a", True],
                              [[3, 1], 2, [2], [2, 4]], [1, 1.0, Int64(1), Decimal128("1.0")]]):
        rows = [{"_id": j, "k": k} for j, k in enumerate(keys)]
        yield f"ranks-{i}", window({"sortBy": {"k": 1}, "output": ranks}, 1, rows), []

    for op in ("$sum", "$avg", "$count", "$min", "$max", "$first", "$last", "$push", "$stdDevPop", "$stdDevSamp"):
        function = {op: {} if op == "$count" else "$v"}
        for i, bounds in enumerate([None, ["unbounded", "unbounded"], ["unbounded", "current"],
                                    ["current", "current"], [-2, 0], [-1, 1], [0, "unbounded"],
                                    [1, 2], ["unbounded", -1], [-3, -1]]):
            for j, opts in enumerate([SORT, {**SORT, "partitionBy": "$p"}, {}]):
                fn = function if bounds is None else {**function, "window": {"documents": bounds}}
                spec = {**opts, "output": {"r": fn}}
                yield f"bounds-{op}-{i}-{j}", window(spec, (i + j) % 3), []
    for i, bounds in enumerate([None, 1, [], {"unknown": 1}, {"documents": 1}, {"documents": []},
                                {"documents": [0]}, {"documents": [1, 0]}, {"documents": ["x", "current"]},
                                {"documents": [-0.5, 1]}, {"documents": [0, 0], "unit": "hour"},
                                {"documents": [0, 0], "range": [0, 1]}]):
        yield f"bad-bounds-{i}", window({**SORT, "output": {"r": {"$sum": "$v", "window": bounds}}}), []
    for i, fn in enumerate([{"$count": "$v"}, {"$count": {"v": 1}}, {"$sum": [1]}, {"$first": []},
                             {"$sum": "$v", "unknown": 1}, {"$sum": "$v", "$avg": "$v"}]):
        yield f"bad-window-acc-{i}", window({**SORT, "output": {"r": fn}}), []
    for i, part in enumerate([{}, {"partitionBy": "$p"}]):
        for j, direction in enumerate([1, -1]):
            spec = {**part, "sortBy": {"_id": direction}, "output": {
                "total": {"$sum": "$v"}, "moving": {"$avg": "$v", "window": {"documents": [-1, 1]}},
                "running": {"$count": {}, "window": {"documents": ["unbounded", 0]}},
                "next": {"$first": "$k", "window": {"documents": [1, 1]}},
                "original": {"$push": "$v"}, "v": {"$linearFill": "$v"}, **ranks}}
            yield f"mixed-bounds-{i}-{j}", window(spec, 1, apiVersion="1", apiStrict=True), []


def capture(address, client):
    setup = [{"dropDatabase": 1}, {"insert": "left", "documents": ROWS}]
    return capture_pipeline(address, client, "window_probe", setup, cases())


def window_cases(addresses, client):
    return compare_pipeline(addresses, client, capture)
