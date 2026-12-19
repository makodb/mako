"""N-element window selections with running, moving and whole partition frames."""
from bson import Decimal128, Int64

from aggregation_replay import aggregate, capture_pipeline, compare_pipeline
from window_cases import ROWS, SORT, window

OPERATORS = ("$firstN", "$lastN", "$minN", "$maxN")
BOUNDS = [None, ["unbounded", "current"], ["current", "current"], [-2, 0], [1, 3],
          ["unbounded", -1], [-1, "unbounded"], [8, 9], [-10, -8]]


def select(op, n, bounds, expr="$v"):
    column = {op: {"input": expr, "n": n}}
    if bounds is not None:
        column["window"] = {"documents": bounds}
    return column


def cases():
    for op in OPERATORS:
        for i, n in enumerate([0.0, "$v", Decimal128("-1.0"), 1, {"$add": [1, 2]}]):
            for batch in (0, 1):
                spec = {**SORT, "output": {"r": select(op, n, None)}}
                yield f"empty-{op}-{i}-{batch}", window(spec, batch, []), []
        for i, bounds in enumerate([["unbounded", "current"], [-4, 0], [-1, "unbounded"], ["unbounded", 1]]):
            spec = {"sortBy": {}, "output": {"r": select(op, 2, bounds)}}
            rows = [{"_id": k, "v": v} for k, v in enumerate([1, 1.0, Int64(1), Decimal128("1.0")])]
            yield f"ties-{op}-{i}", window(spec, 1, rows), []
        for i, arg in enumerate([
            None, 3, [], {}, {"n": 2}, {"input": "$v"}, {"input": 2, "n": 1, "extra": True},
            {"n": {"$bad": 1}, "input": "$v"}, {"input": {"$bad": 1}, "n": 1},
            *[{"input": "$v", "n": n} for n in (None, False, "3", "$p", "$$ROOT", [], 0, -1, 2.5,
                                               Decimal128("1.2"), {"$add": [1, 1]})],
        ]):
            yield f"args-{op}-{i}", window({**SORT, "output": {"r": {op: arg}}}), []
        for i, bounds in enumerate(BOUNDS):
            for j, opts in enumerate([{}, SORT, {**SORT, "partitionBy": "$p"}, {"sortBy": {"_id": -1}}]):
                output = {"r": select(op, 2, bounds)}
                yield f"frame-{op}-{i}-{j}", window({**opts, "output": output}, (i + j) % 3), []
        for i, n in enumerate([1, Int64(2), 3.0, Decimal128("4"), 2**40, {"$add": [1, 1]}]):
            for j, key in enumerate(["$v", "$k", {"$add": ["$v", 1]}]):
                column = select(op, n, ["unbounded", "current"], key)
                spec = {**SORT, "output": {"r": column}}
                yield f"running-{op}-{i}-{j}", window(spec, 1, apiVersion="1", apiStrict=True), []

    series = [
        [None, True, False, [1], [], "b", "a", {"x": 2}, 1, "b", None],
        [Int64(2), 1.0, Decimal128("2.0"), 3, 1, 2.0, 2, Int64(1)],
        [None, None, None],
        [],
    ]
    for i, bounds in enumerate(BOUNDS):
        output = {op[1:]: select(op, 3, bounds) for op in OPERATORS}
        spec = {**SORT, "output": output}
        for j, values in enumerate(series):
            rows = [{"_id": k, "v": v} for k, v in enumerate(values)]
            yield f"mixed-{i}-{j}", window(spec, 1, rows), []
        yield f"collection-{i}", aggregate([{"$setWindowFields": spec}], 1), []
        yield f"facet-{i}", aggregate([{"$facet": {"selections": [{"$setWindowFields": spec}]}}]), []


def capture(address, client):
    setup = [{"dropDatabase": 1}, {"insert": "left", "documents": ROWS}]
    return capture_pipeline(address, client, "window_selection_probe", setup, cases())


def window_selection_cases(addresses, client):
    return compare_pipeline(addresses, client, capture)
