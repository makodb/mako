"""Positive and negative window shifts in single-row cursor batches."""
from bson import Decimal128, Int64

from aggregation_replay import aggregate, capture_pipeline, compare_pipeline
from window_cases import ROWS, SORT, window


def cases():
    base = {"by": 1, "output": "$v"}
    for i, arg in enumerate([
        None, 1, [], {}, {"output": 1}, {"by": 1}, {**base, "unknown": 1},
        *[{**base, "by": x} for x in (None, True, "1", 1.5, 2**40, -2**40, {"$add": [1, 1]})],
        *[{**base, "default": x} for x in ("$p", "$$ROOT", {"$add": [1, "$k"]})],
        {**base, "output": {"$bad": "x"}},
    ]):
        yield f"arguments-{i}", window({**SORT, "output": {"r": {"$shift": arg}}}), []
    for i, extra in enumerate([{"window": {}}, {"unknown": 1}, {"$sum": 1}]):
        yield f"extra-{i}", window({**SORT, "output": {"r": {"$shift": base, **extra}}}), []
    for i, by in enumerate([-2147483648, -9, -2, -1, 0, 1, 2, 9, 2147483647, 1.0, Int64(-1), Decimal128("2")]):
        for j, opts in enumerate([{}, SORT, {**SORT, "partitionBy": "$p"}, {"sortBy": {"_id": -1}},
                                  {"sortBy": {"p": 1, "_id": -1}}]):
            spec = {**opts, "output": {"r": {"$shift": {"by": by, "output": "$v", "default": 99}}}}
            yield f"offset-{i}-{j}", window(spec, (i + j) % 3), []
    for i, value in enumerate([None, False, 0, "absent", {"$literal": "$x"}, {"k": 1}, [1, 2], {"$add": [2, 3]}]):
        for by in (-1, 0, 1):
            args = {"by": by, "output": "$v", "default": value}
            rows = [{"_id": 1, "v": None}, {"_id": 2}, {"_id": 3, "v": False}, {"_id": 4, "v": 4}]
            yield f"default-{i}-{by}", window({**SORT, "output": {"r": {"$shift": args}}}, 1, rows), []
    for i, part in enumerate([{}, {"partitionBy": "$p"}, {"partitionBy": "$k"}]):
        output = {
            "v": {"$shift": {"by": -1, "output": "$_id"}},
            "future": {"$shift": {"by": 2, "output": "$v"}},
            "other": {"$shift": {"by": -2, "output": {"$add": ["$v", 1]}, "default": 100}},
            "nested.id": {"$shift": {"by": 1, "output": "$_id"}},
            "rank": {"$rank": {}},
            "running": {"$sum": "$v", "window": {"documents": ["unbounded", 0]}},
        }
        spec = {**SORT, **part, "output": output}
        yield f"mixed-{i}", window(spec, 1, apiVersion="1", apiStrict=True), []
        yield f"collection-{i}", aggregate([{"$setWindowFields": spec}], 1), []
        yield f"facet-{i}", aggregate([{"$facet": {"shifted": [{"$setWindowFields": spec}]}}]), []
        combined = {**output, "total": {"$sum": "$v"}, "estimate": {"$linearFill": "$v"}}
        spec = {**spec, "output": combined}
        yield f"shared-{i}", window(spec, 1), []
        yield f"limit-{i}", window(spec, 0, tail=[{"$limit": 2}]), []


def capture(address, client):
    setup = [{"dropDatabase": 1}, {"insert": "left", "documents": ROWS}]
    return capture_pipeline(address, client, "shift_probe", setup, cases())


def shift_cases(addresses, client):
    return compare_pipeline(addresses, client, capture)
