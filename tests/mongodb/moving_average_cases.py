"""Exponential moving averages over mixed BSON inputs and partitions."""
from bson import Decimal128, Int64

from aggregation_replay import aggregate, capture_pipeline, compare_pipeline
from window_cases import ROWS, SORT, window


def cases():
    op = "$expMovingAvg"
    period = {"input": "$v", "N": 3}
    for i, arg in enumerate([
        None, 1, [], {}, {"input": "$v"}, {"N": 3}, {"N": 3, "alpha": 0.5},
        {**period, "alpha": 0.3}, {**period, "other": 1}, {"input": "$v", "n": 1},
        {"input": {"$bad": 1}, "N": 0}, {"N": 0, "input": {"$bad": 1}},
        *[{**period, "N": v} for v in (None, False, "1", [1], {"$add": [1, 1]}, 0, -1, -3.0,
                                       0.5, Decimal128("1.2"), float("nan"), float("-inf"),
                                       Decimal128("0"), Decimal128("-1"), Decimal128("1E-450"),
                                       Decimal128("1.9999999999999999999"), Decimal128("NaN"))],
        *[{"input": "$v", "alpha": v} for v in (None, False, "0.5", {}, 0, 1.0, 2, -0.1,
                                                 Decimal128("1"), float("inf"), float("nan"), 0.9999999999999999)],
    ]):
        for j, sort in enumerate([{}, SORT]):
            yield f"args-{i}-{j}", window({**sort, "output": {"r": {op: arg}}}), []
    for i, extra in enumerate([{"window": {}}, {"window": {"documents": ["unbounded", "current"]}},
                               {"unknown": 0}, {"$avg": "$v"}]):
        yield f"extra-{i}", window({**SORT, "output": {"r": {op: period, **extra}}}), []

    for by in (-1, 0, 1):
        output = {"r": {op: period}, "offset": {"$shift": {"output": "$_id", "by": by}}}
        yield f"empty-sort-{by}", window({"sortBy": {}, "output": output}, 1), []

    inputs = [
        [None, True, "text", [], {}, False],
        [None, 1, "x", 0.1, Decimal128("8.32"), 2, None],
        [Decimal128("4"), 1, 7, 11, -2, 55, Decimal128("5.000")],
        [Int64(2**54 + 1), 0, -20, 0.001, 7, 1000000, -0.001],
        [1, float("inf"), 2, float("-inf"), 3, float("nan")],
    ]
    for i, parameter in enumerate([
        *[{"N": n} for n in (1, 2, 3.0, Int64(6), Decimal128("3.0"), 2**33, 2**63 - 1, 1e30, float("inf"))],
        *[{"alpha": a} for a in (0.25, 0.1, 0.9999, Decimal128("0.50"), Decimal128("1E-450"),
                                 Decimal128("0.999999999999999999999"))],
    ]):
        output = {"r": {op: {"input": "$v", **parameter}}}
        for j, values in enumerate(inputs):
            rows = [{"_id": k, "v": v} for k, v in enumerate(values)]
            yield f"series-{i}-{j}", window({**SORT, "output": output}, (i + j) % 3, rows), []
        for j, options in enumerate([{}, SORT, {**SORT, "partitionBy": "$p"},
                                     {"sortBy": {"p": 1, "_id": -1}, "partitionBy": "$k"}]):
            spec = {**options, "output": output}
            yield f"sorted-{i}-{j}", window(spec, 1, apiVersion="1", apiStrict=True), []

    for i, part in enumerate([{}, {"partitionBy": "$p"}, {"partitionBy": "$k"}]):
        output = {
            "v": {op: period},
            "nested.value": {op: {"alpha": Decimal128("0.15"), "input": {"$add": ["$v", 2]}}},
            "previous": {"$shift": {"output": "$v", "by": -1}},
            "total": {"$sum": "$v"},
        }
        spec = {**SORT, **part, "output": output}
        yield f"mixed-{i}", window(spec, 1), []
        yield f"collection-{i}", aggregate([{"$setWindowFields": spec}], 1), []
        yield f"facet-{i}", aggregate([{"$facet": {"avg": [{"$setWindowFields": spec}]}}]), []


def capture(address, client):
    setup = [{"dropDatabase": 1}, {"insert": "left", "documents": ROWS}]
    return capture_pipeline(address, client, "moving_average_probe", setup, cases())


def moving_average_cases(addresses, client):
    return compare_pipeline(addresses, client, capture)
