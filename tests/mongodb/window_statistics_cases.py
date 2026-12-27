"""Whole, running and removable windows for sets, medians and percentiles."""
from bson import Decimal128, Int64

from aggregation_replay import aggregate, capture_pipeline, compare_pipeline
from window_cases import ROWS, SORT, window

MEDIAN = {"input": "$v", "method": "approximate"}
PERCENTILE = {**MEDIAN, "p": [1, 0.5, 0.25, 0.75, 0, 0.5]}
FRAMES = [None, *[{"documents": pair} for pair in [
    ["unbounded", "current"], ["current", "current"], [-2, 0], [0, 2], ["unbounded", -1],
    [1, "unbounded"], [-100, 100], [20, 21],
]], {"range": [-2, 1]}, {"range": ["unbounded", 1]}]
# Set order is unspecified for whole and cumulative windows. Make the
# ordering explicit inside the tested pipeline before comparing raw BSON.
ORDER = {"$set": {"members": {"$sortArray": {"input": "$members", "sortBy": 1}}}}


def columns(frame):
    options = {} if frame is None else {"window": frame}
    return {
        "members": {"$addToSet": "$v", **options},
        "median": {"$median": MEDIAN, **options},
        "quantiles": {"$percentile": PERCENTILE, **options},
    }


def cases():
    for op, base in [("$median", MEDIAN), ("$percentile", PERCENTILE)]:
        for i, arg in enumerate([
            None, 1, [], {}, {"input": 1}, {"method": "approximate"}, MEDIAN, {**base, "other": 1},
            {**base, "input": {"$bad": 1}}, {**base, "input": [1, 2]}, {**base, "input": None},
            *[{**base, "method": value} for value in (None, True, 2, "exact", "discrete", {}, "approximate")],
        ]):
            yield f"args-{op}-{i}", window({**SORT, "output": {"r": {op: arg}}}), []
        for i, extra in enumerate([{"unknown": 3}, {"$min": 1}, {"window": 1}, {"window": {"documents": [2, 0]}}]):
            yield f"extra-{op}-{i}", window({**SORT, "output": {"r": {op: base, **extra}}}), []
    for i, p in enumerate([
        "$p", "$$REMOVE", ["$v"], {"$add": ["$v", 1]}, None, [], 1, {}, {"a": 2}, [None], [True],
        ["0.5"], [-1.0], [2], [float("nan")], [Decimal128("2.0")], [0.5, {"$add": [0.25, 0.25]}],
        [Decimal128("0.2"), 1, 0.9], {"$literal": [0, 0.5, 1]},
    ]):
        spec = {**SORT, "output": {"r": {"$percentile": {**MEDIAN, "p": p}}}}
        yield f"probability-{i}", window(spec, 1), []
    for i, frame in enumerate(FRAMES):
        output = columns(frame)
        for j, part in enumerate([{}, {"partitionBy": "$p"}, {"partitionBy": "$k"}]):
            spec = {**SORT, **part, "output": output}
            yield f"partition-{i}-{j}", window(spec, 1, tail=[ORDER], apiVersion="1", apiStrict=True), []
            pipeline = [{"$setWindowFields": spec}, ORDER]
            yield f"collection-{i}-{j}", aggregate(pipeline, 1), []
            yield f"facet-{i}-{j}", aggregate([{"$facet": {"result": pipeline}}], 1), []
        for j, values in enumerate([
            [], [None, False, True, {}, [1, 2], "v", [1, 2]], [0.5, 2, -1, -1, 0.75, 5, 1],
            [1, Int64(1), Decimal128("1"), 2.0, 1.0, 1, 3, 0, 2],
            [None, Decimal128("3.15"), "v", 5, Int64(2**55 + 1), [1, 2], 4, True],
            [float("-inf"), -3, 0, 1, float("inf")], [float("nan"), 1, 2, 3, 4],
            [1, 2, float("nan"), 3, 4], [1, 2, 3, 4, float("nan")],
        ]):
            rows = [{"_id": k, "v": v} for k, v in enumerate(values)]
            yield f"series-{i}-{j}", window({**SORT, "output": output}, (i + j) % 3, rows, [ORDER]), []
        if frame is not None and list(frame.values())[0][0] != "unbounded":
            spec = {**SORT, "output": {"r": {"$addToSet": "$v", "window": frame}}}
            yield f"moving-order-{i}", window(spec, 1), []
    # Exercise compression without storing thousands of source documents.
    for count in (6100, 12005):
        spec = {"output": {"median": {"$median": MEDIAN}, "quantiles": {"$percentile": PERCENTILE}}}
        pipeline = [{"$documents": [{"v": {"$range": [0, count]}}]}, {"$unwind": "$v"},
                    {"$setWindowFields": spec}, {"$limit": 1}]
        yield f"compressed-{count}", aggregate(pipeline, 1, 1), []


def capture(address, client):
    setup = [{"dropDatabase": 1}, {"insert": "left", "documents": ROWS}]
    return capture_pipeline(address, client, "window_statistics_probe", setup, cases())


def window_statistics_cases(addresses, client):
    return compare_pipeline(addresses, client, capture)
