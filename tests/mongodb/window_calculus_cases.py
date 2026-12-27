"""Endpoint differences and trapezoids over numeric and dated windows."""
from datetime import datetime, timedelta

from bson import Decimal128, Int64

from aggregation_replay import aggregate, capture_pipeline, compare_pipeline
from window_cases import SORT, window

OPS = ("$derivative", "$integral")
DATES = ("millisecond", "second", "minute", "hour", "day", "week")
START = datetime(2024, 2, 28)
BY = {"sortBy": {"t": 1}}
BASE = {"documents": [-1, 0]}
ROWS = [{"_id": k, "p": k % 2, "v": v, "t": t, "d": START + timedelta(minutes=t)}
        for k, (t, v) in enumerate([(0, 4), (1, 3), (1, 2), (4, -4), (5, 6), (8, 1), (13, 2)])]
EDGES = [["unbounded", "unbounded"], ["unbounded", "current"], ["current", "current"],
         [-1, 0], [0, 2], [-2, 1], ["unbounded", -1], [1, "unbounded"], [20, 29]]


def single(op, arg, frame=BASE, extra=None):
    spec = {op: arg}
    if frame is not None:
        spec["window"] = frame
    return {"output": {"r": {**spec, **(extra or {})}}}


def both(frame, unit=None):
    arg = {"input": "$v"}
    if unit is not None:
        arg["unit"] = unit
    return {"output": {"slope": {OPS[0]: arg, "window": frame}, "area": {OPS[1]: arg, "window": frame}}}


def cases():
    for op in OPS:
        arg = {"input": "$v"}
        for i, operand in enumerate([
            None, True, "v", 0, 3.0, [], {}, {"unit": "second"}, {"unknown": 0},
            {"input": {"$bad": 1}}, {**arg, "extra": True}, {"input": 1}, {"input": None},
            *[{**arg, "unit": v} for v in [2, [], None, {}, "minute", "months", "year", "quarter",
                                           "month", "millisecond", "second", "Week", "bad"]],
        ]):
            yield f"operand-{op}-{i}", window({**SORT, **single(op, operand)}, 1, ROWS), []
        for i, sort in enumerate([{}, {"sortBy": {}}, SORT, BY, {"sortBy": {"t": -1}},
                                  {"sortBy": {"t": 1, "_id": 1}}]):
            for j, frame in enumerate([None, {}, BASE, {"documents": ["unbounded", "unbounded"]},
                                      {"range": [-1, 0]}, 2, {"documents": [1, 0]}]):
                spec = {**sort, **single(op, arg, frame)}
                yield f"sort-{op}-{i}-{j}", window(spec, (i + j) % 3, ROWS), []
        for i, extra in enumerate([{"other": 1}, {"$avg": 1}]):
            yield f"extra-{op}-{i}", window({**SORT, **single(op, arg, extra=extra)}, 1, ROWS), []
        for i, values in enumerate([
            [None, 1, 5], [2, None, 5], [1, 2, None], [1, "bad", 4], [1, [], 3], [1, True, 3],
            [1, {}, 5], [1, START, START], [START, START + timedelta(hours=1), START],
            [1, float("nan"), 3, 4], [1, float("inf"), 4, 5], [1, Decimal128("NaN"), 3, 4],
            [1, Decimal128("Infinity"), 3, 4],
        ]):
            for j, frame in enumerate([BASE, {"documents": ["unbounded", "unbounded"]},
                                       {"documents": [0, 1]}, {"documents": ["unbounded", 0]}]):
                rows = [{"_id": k, "v": v} for k, v in enumerate(values)]
                yield f"values-{op}-{i}-{j}", window({**SORT, **single(op, arg, frame)}, 1, rows), []
        for i, keys in enumerate([
            [0, 1, 1, 2], [1, "bad"], [None, 1], [START, START], [1, START], [1, []],
            [1.0, Decimal128("1.5"), 3], [0, float("nan"), 1, 2], [0, 1, float("inf")],
        ]):
            rows = [{"_id": k, "t": t, "v": k + 1} for k, t in enumerate(keys)]
            for j, operand in enumerate([arg, {**arg, "unit": "hour"}]):
                yield f"key-{op}-{i}-{j}", window({**BY, **single(op, operand)}, 1, rows), []
    for i, edges in enumerate(EDGES):
        for j, frame in enumerate([{"documents": edges}, {"range": edges}]):
            for k, part in enumerate([{}, {"partitionBy": "$p"}]):
                spec = {**BY, **part, **both(frame)}
                pipeline = [{"$setWindowFields": spec}]
                yield f"collection-{i}-{j}-{k}", aggregate(pipeline, 1), []
                yield f"facet-{i}-{j}-{k}", aggregate([{"$facet": {"result": pipeline}}], 1), []
                yield f"strict-{i}-{j}-{k}", window(spec, 1, ROWS, apiVersion="1", apiStrict=True), []
            for k, unit in enumerate(DATES):
                dated = {**frame, "unit": "minute"} if j else frame
                spec = {"sortBy": {"d": 1}, **both(dated, unit)}
                yield f"dated-{i}-{j}-{k}", window(spec, k % 3, ROWS), []
            for k, values in enumerate([
                [], [1], [1, 2, 3, 4], [1.5, -2.3, -4, 7, 1.25],
                [Decimal128("1.5"), 2, 5, Decimal128("3.200"), -1, 0],
                [Int64(2**55 + 3), 1, Int64(2**55 + 5), 2],
            ]):
                rows = [{"_id": n, "v": v} for n, v in enumerate(values)]
                yield f"series-{i}-{j}-{k}", window({**SORT, **both(frame)}, (i + k) % 3, rows), []

    for op in OPS:
        for i, arg in enumerate([None, {}, {"input": "$v", "unit": "year"}, {"input": {"$bad": 1}}]):
            for j, spec in enumerate([single(op, arg, None), single(op, arg, BASE),
                                      {**SORT, **single(op, arg, None)}, {**SORT, **single(op, arg, 1)}]):
                yield f"precedence-{op}-{i}-{j}", window(spec, 1, ROWS), []
        for i, values in enumerate([[1, 0, 4, 5], [1, 2, 3, 0], [0, 2, 3, 4]]):
            rows = [{"_id": k, "v": v, "p": int(k >= 2)} for k, v in enumerate(values)]
            arg = {"input": {"$divide": [10, "$v"]}}
            for j, frame in enumerate([BASE, {"documents": ["unbounded", "unbounded"]},
                                       {"documents": [1, 2]}, {"documents": ["unbounded", 0]},
                                       {"documents": [-2, -1]}, {"range": [1, 2]}]):
                for k, part in enumerate([{}, {"partitionBy": "$p"}]):
                    spec = {**SORT, **part, **single(op, arg, frame)}
                    yield f"endpoint-{op}-{i}-{j}-{k}", window(spec, 1, rows), []
    for i, keys in enumerate([[0, 1, 2, 5, 7], [1, 2, 2, 4, 5], [0, 0.25, 2, 3.5, 6]]):
        rows = [{"_id": k, "a": {"t": t}, "v": Decimal128(str(k + 0.5))} for k, t in enumerate(keys)]
        for j, frame in enumerate([BASE, {"range": [0, 2]}, {"documents": [1, 2]}]):
            spec = {"sortBy": {"a.t": 1}, **both(frame)}
            yield f"nested-{i}-{j}", window(spec, 1, rows), []
    for i, bad in enumerate([None, "bad", [], {"a": 0}]):
        rows = [{"_id": k, "v": v, "p": int(k >= 2)} for k, v in enumerate([1, 4, bad, 5, 6])]
        for j, frame in enumerate([BASE, {"documents": ["unbounded", 0]}, {"documents": [0, 2]}]):
            for k, part in enumerate([{}, {"partitionBy": "$p"}]):
                spec = {**SORT, **part, **both(frame)}
                yield f"mixed-error-{i}-{j}-{k}", window(spec, 2, rows), []


def capture(address, client):
    setup = [{"dropDatabase": 1}, {"insert": "left", "documents": ROWS}]
    return capture_pipeline(address, client, "window_calculus_probe", setup, cases())


def window_calculus_cases(addresses, client):
    return compare_pipeline(addresses, client, capture)
