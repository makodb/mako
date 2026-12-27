"""Compare automatic bucket boundaries, ordered accumulators and cursor batches."""
from bson import Decimal128, Int64

from aggregation_replay import aggregate, capture_pipeline, compare_pipeline

DB = "auto_probe"
BASE = {"groupBy": "$k", "buckets": 3}


def bucket(**options):
    return {"$bucketAuto": {**BASE, **options}}


def cases():
    for i, spec in enumerate([
        None, 1, [], {}, {"groupBy": "$k"}, {"buckets": 1}, {**BASE, "bad": 1},
        *[{**BASE, "groupBy": v} for v in (None, 0, {}, {"k": "$k"}, ["$k"], "k", "$", "$$bad")],
        *[{**BASE, "buckets": v} for v in (2.5, "1", None, False, 0, -2, 2 ** 31)],
        *[{**BASE, "output": v} for v in ([], None, {"n": 1}, {"n": {"$sum": [1]}}, {"n": {"$foo": 1}})],
        *[{**BASE, "granularity": v} for v in ([], 1, "bad")],
    ]):
        yield f"invalid-{i}", aggregate([{"$bucketAuto": spec}]), []
    for size in range(1, 13):
        for n in (2, 3, 4, 6):
            yield f"size-{size}-{n}", aggregate([{"$sort": {"_id": 1}}, {"$limit": size}, bucket(buckets=n)], 1), []
    for i, output in enumerate([
        {}, {"_id": {"$sum": 1}}, {"n": {"$count": {}}},
        {"lo": {"$min": "$k"}, "hi": {"$max": "$k"}, "sum": {"$sum": "$k"}, "avg": {"$avg": "$k"}},
        {"first": {"$first": "$k"}, "last": {"$last": "$k"}, "items": {"$push": "$k"}},
        {"first": {"$firstN": {"n": 2, "input": "$k"}}, "last": {"$lastN": {"n": 2, "input": "$k"}}},
        {"first": {"$first": "$$ROOT"}, "ids": {"$push": "$_id"}},
        {"stats": {"$stdDevPop": "$k"}},
    ]):
        for direction in (-1, 1):
            yield f"output-{i}-{direction}", aggregate([{"$sort": {"_id": direction}}, bucket(output=output)], 0), []
    for i, values in enumerate([
        [], [1], [2, 2, 2, 2], [2, 2, 3, 3, 3, 3, 4, 5, 6, 7],
        [0, 0, 0, 1, 2, 3, 4, 5, 6, 7], [None, 1, "a", "b", True],
        [[3], [1], [2], [1], []], [{"x": 1}, {}, {"x": 0}], [None, None, None, 1, 2, 5],
    ]):
        for n in (2, 3, 4):
            rows = [{"k": x} for x in values]
            yield f"duplicate-{i}-{n}", aggregate([{"$documents": rows}, bucket(buckets=n)], 1, 1), []
    for i, expr in enumerate(["$missing", {"$mod": ["$k", 2]}, {"$add": ["$k", 3]}, {"$literal": 1}]):
        yield f"expr-{i}", aggregate([bucket(groupBy=expr)]), []
    for granularity in ("POWERSOF2", "R5", "R10", "R20", "R40", "R80", "1-2-5",
                        "E6", "E12", "E24", "E48", "E96", "E192"):
        for i, values in enumerate([
            [0], [0, 0, 1, 2, 3], [0, 0, 0, 3, 4, 12], [1, 1, 1, 1, 1, 1, 2, 3, 4, 5, 6],
            list(range(1, 10)), [2, 2, 4, 4], [0.123, 0.2, 0.5, 1.2], [-1], [None], ["x"], [float("nan")],
            [100, 334, 335, 336, 918, 919, 920, 975, 1000],
            [Decimal128(str(n)) for n in [0, 1, 2, 3, 4, 5, 6, 8]],
            [Decimal128(str(n)) for n in [1, 2, 4, 8, 16, 32]],
            [Int64(n) for n in [1, 2, 3, 4, 5, 6]], [2 ** 31, 2 ** 32, 2 ** 33], [0.0, 0.0],
        ]):
            rows = [{"k": x} for x in values]
            yield f"series-{granularity}-{i}", aggregate([{"$documents": rows}, bucket(granularity=granularity)], 1, 1), []
    yield "empty", aggregate([bucket()], 0, "missing"), []
    yield "facet", aggregate([{"$facet": {"a": [bucket()], "b": [bucket(buckets=2)]}}]), []
    yield "lookup", aggregate([{"$limit": 1}, {"$lookup": {
        "from": "left", "pipeline": [bucket()], "as": "joined"}}]), []
    yield "compose", aggregate([bucket(), {"$sort": {"_id.max": -1}}, {"$limit": 2}, {"$project": {"count": 1}}]), []
    yield "stable", aggregate([bucket()], 1, apiVersion="1", apiStrict=True), []
    yield "let", aggregate([bucket(groupBy={"$add": ["$k", "$$n"]})], 1, let={"n": 2}), []
    yield "no-disk", aggregate([bucket()], 0, allowDiskUse=False), []


def capture(address, client):
    values = [8, 5, 3, 7, 1, 9, 4, 6, 2, 10, 11, 12]
    rows = [{"_id": i, "k": v} for i, v in enumerate(values)]
    return capture_pipeline(address, client, DB, [{"dropDatabase": 1}, {"insert": "left", "documents": rows}], cases())


def bucket_auto_cases(addresses, client):
    return compare_pipeline(addresses, client, capture)
