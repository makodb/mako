"""Ranked window selection, ties, output expressions and compound keys."""
from bson import Decimal128, Int64

from aggregation_replay import aggregate, capture_pipeline, compare_pipeline
from window_cases import ROWS, SORT, window

OPS = ("$top", "$bottom", "$topN", "$bottomN")
FRAMES = [None, *[{"documents": edges} for edges in [
    ["unbounded", "current"], ["current", "current"], [-2, 0], [-1, 1], [0, 2],
    ["unbounded", -1], [1, "unbounded"], [-100, 100], [20, 21],
]], {"range": [-2, 1]}, {"range": ["unbounded", 1]}, {"range": [1, 3]}]


def options(op, sort, output, n):
    return {"sortBy": sort, "output": output, **({"n": n} if op.endswith("N") else {})}


def columns(frame, sort, output="$_id", n=2):
    bounds = {"window": frame} if frame is not None else {}
    return {op[1:]: {op: options(op, sort, output, n), **bounds} for op in OPS}


def cases():
    for op in OPS:
        valid = options(op, {"k": 1}, "$_id", 2)
        for i, arg in enumerate([
            None, 1, 1.0, "x", [], {}, {"output": "$v"}, {"n": 2}, {"sortBy": {"v": 1}},
            {"n": 1, "output": "$v"}, {"output": "$v", "sortBy": {"k": 1}},
            {"n": 1, "sortBy": {"v": 1}}, {**valid, "other": 1}, {**valid, "input": 2},
            {**valid, "output": {"$bad": 1}}, {**valid, "output": "$$UNKNOWN"},
            *[{**valid, "sortBy": s} for s in [None, 1, {}, [], [1], {"v": 0}, {"v": True},
                {"": 1}, {"$natural": 1}, {"k": 1.0}, {"k": -2}, {"k": "a"}, {"k": {"$meta": "textScore"}}]],
            *[{**valid, "n": n} for n in [0, -1, 1, True, [], 1.5, Decimal128("1.25"), "2", "$p",
                                          "$$ROOT", {"$bad": 1}, {"$add": [1, 1]}]],
        ]):
            spec = {**SORT, "output": {"r": {op: arg}}}
            yield f"parse-{op}-{i}", window(spec, i % 3), []
        for i, extra in enumerate([{"other": 1}, {"$max": 1}, {"window": 1}, {"window": {"documents": [2, 1]}}]):
            yield f"extra-{op}-{i}", window({**SORT, "output": {"r": {op: valid, **extra}}}), []
        if op.endswith("N"):
            for i, n in enumerate([0, -1, "$v", "$$ROOT", Int64(2), Decimal128("3"), {"$divide": [1, 0]}]):
                for j, rows in enumerate([[], ROWS]):
                    spec = {**SORT, "output": {"r": {op: {**valid, "n": n}, "window": FRAMES[3]}}}
                    yield f"n-{op}-{i}-{j}", window(spec, 0, rows), []
    for i, frame in enumerate(FRAMES):
        for j, part in enumerate([{}, {"partitionBy": "$p"}, {"partitionBy": "$k"}]):
            spec = {**SORT, **part, "output": columns(frame, {"k": 1, "_id": -1}, "$v")}
            yield f"strict-{i}-{j}", window(spec, 1, apiVersion="1", apiStrict=True), []
            pipeline = [{"$setWindowFields": spec}]
            yield f"collection-{i}-{j}", aggregate(pipeline, 1), []
            yield f"facet-{i}-{j}", aggregate([{"$facet": {"result": pipeline}}], 1), []
        for j, keys in enumerate([
            [], [1, 1, 1, 1, 1, 1], [3, 2, 1, 3, 3, 1, 2], [1, Int64(1), Decimal128("1"), 1.0, 2, 3],
            [1, [1, 2], 3, [0, 5], None, [], 4], ["v", True, False, -1, {}, {"a": 1}, [0], None],
            [[{"a": 2}, {"a": 1}], {"a": 5}, {"a": [3, 5]}, {"a": 0}, {}],
        ]):
            rows = [{"_id": k, "k": key} for k, key in enumerate(keys)]
            for direction in [1, -1]:
                spec = {**SORT, "output": columns(frame, {"k.a" if j == 6 else "k": direction})}
                yield f"keys-{i}-{j}-{direction}", window(spec, (i + j) % 3, rows), []
        for j, expr in enumerate(["$$ROOT", {"key": "$k", "value": "$v"}, ["$_id", "$v"],
                                  "$missing", {"$add": ["$v", 1]}]):
            spec = {**SORT, "output": columns(frame, {"k": 1}, expr, Int64(3))}
            yield f"output-{i}-{j}", window(spec, (i + j) % 3), []
        rows = [{"_id": 1, "a": [1, 2], "b": [2, 3]}]
        spec = {**SORT, "output": columns(frame, {"a": 1, "b": -1})}
        yield f"parallel-{i}", window(spec, 1, rows), []

    for i, keys in enumerate([
        [3, 3, 4, 5, 3, 4, 2, 2, 5, 1, 4, 1, 1, 5],
        [1] * 20, [k % 3 for k in range(20)], [None, 0, 1, None, 2, None, 1, 1, None],
    ]):
        rows = [{"_id": k, "k": v, "t": k // 3} for k, v in enumerate(keys)]
        for j, frame in enumerate([None, FRAMES[1], {"documents": [-4, 3]}, {"range": [-1, 1]}]):
            for k, n in enumerate([1, 3, 6, 2**40]):
                spec = {"sortBy": {"t": 1}, "output": columns(frame, {"k": -1}, "$_id", n)}
                yield f"ties-{i}-{j}-{k}", window(spec, 2, rows), []
    rows = [{"_id": k, "a": [{"x": k, "y": 1}, {"x": 5 - k, "y": 3}]} for k in range(6)]
    for i, pattern in enumerate([{"a.x": 1}, {"a.x": 1, "a.y": -1}, {"a.0.x": 1}, {"a": 1, "_id": -1}]):
        for j, frame in enumerate([None, FRAMES[1], FRAMES[3], FRAMES[10]]):
            yield f"paths-{i}-{j}", window({**SORT, "output": columns(frame, pattern)}, 1, rows), []
    for i, expr in enumerate([{"$divide": [1, "$v"]}, {"$size": "$v"}, "$$REMOVE"]):
        for j, frame in enumerate([None, FRAMES[1], FRAMES[3], FRAMES[5], FRAMES[7], FRAMES[10]]):
            rows = [{"_id": k, "v": v} for k, v in enumerate([3, 0, 1, 2])]
            spec = {**SORT, "output": columns(frame, {"v": 1}, expr)}
            yield f"evaluation-{i}-{j}", window(spec, 1, rows), []


def capture(address, client):
    setup = [{"dropDatabase": 1}, {"insert": "left", "documents": ROWS}]
    return capture_pipeline(address, client, "window_ranked_probe", setup, cases())


def window_ranked_cases(addresses, client):
    return compare_pipeline(addresses, client, capture)
