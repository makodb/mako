"""Covariance and arithmetic when observations enter and leave a window."""
from bson import Decimal128, Int64

from aggregation_replay import aggregate, capture_pipeline, compare_pipeline
from window_cases import ROWS, SORT, window

FRAMES = [None, *[{"documents": edges} for edges in [
    ["unbounded", "current"], ["current", "current"], [-2, 0], [-1, 1], [0, 2],
    ["unbounded", -1], [1, "unbounded"], [-100, 100], [20, 21],
]], {"range": [-2, 1]}, {"range": ["unbounded", 1]}, {"range": [1, 3]}]
OPS = ("$covariancePop", "$covarianceSamp")
INF = float("inf")
NAN = float("nan")


def outputs(frame, operand):
    options = {} if frame is None else {"window": frame}
    return {"population": {OPS[0]: operand, **options}, "sample": {OPS[1]: operand, **options}}


def cases():
    for op in OPS:
        for i, arg in enumerate([
            None, True, "xy", "$v", 2, [], [1], [2, None], [1, 2, 3], ["$k", "$v"],
            {"x": "$k", "y": "$v"}, {"$literal": [1, 2]}, [{"$multiply": ["$v", 3]}, "$_id"],
            {"$bad": 1}, [{"$divide": [1, 0]}, "$v"],
        ]):
            yield f"args-{op}-{i}", window({"output": {"r": {op: arg}}}, i % 3), []
        for i, extra in enumerate([
            {"other": 3}, {"$max": 1}, {"window": False}, {"window": {"documents": [2, 0]}},
            {"window": {"range": [0, 1]}}, {"window": {"documents": [0, 1]}},
        ]):
            yield f"options-{op}-{i}", window({"output": {"r": {op: ["$v", "$k"], **extra}}}), []
    for i, frame in enumerate(FRAMES):
        for j, part in enumerate([{}, {"partitionBy": "$p"}, {"partitionBy": "$k"}]):
            spec = {**SORT, **part, "output": outputs(frame, ["$k", "$v"])}
            yield f"partition-{i}-{j}", window(spec, 1, apiVersion="1", apiStrict=True), []
            pipeline = [{"$setWindowFields": spec}]
            yield f"collection-{i}-{j}", aggregate(pipeline, 1), []
            yield f"facet-{i}-{j}", aggregate([{"$facet": {"result": pipeline}}], 1), []
        for j, pairs in enumerate([
            [], [None, [], 1, {}, [2, True], ["s", 2], [1, 2, 3], [1, 2], [1], [-2, 2]],
            [[1, 2], [2, 5], [5, 1], [3, 5], [10, -1], [7, 0]],
            [[-1.1, 0.3], [0.2, -5.25], [1.5, 0], [100, 4], [0.3, 6.25], [-1, 2]],
            [[Decimal128("1.50"), 2], [2, 5], [5, 1], [3, 5], [10, -1], [7, 0]],
            [[1, 2], [2, Decimal128("5.05")], [5, 1], [3, 5], [10, -1], [7, 0]],
            [[Int64(2**55 + v), k] for v, k in [(3, 0), (1, 1), (4, -1), (12, 5), (-1, 0)]],
            [[INF, 2], [1, 1], [2, 5], [5, 1], [3, 5], [10, -1]],
            [[1, 1], [2, 5], [INF, -INF], [5, 1], [NAN, 2], [3, 5], [10, -1]],
            [[Decimal128("Infinity"), 1], [2, 3], [0, 5], [Decimal128("NaN"), 2], [1, 1]],
            [[1, 2], [2, 3], [3, -INF], [4, 5], [5, 6], [6, 7], [7, 8]],
            [[1, 1], [-1, 1], [Decimal128("2.1"), INF], [1, 0.5], [2, 3], [4, 1]],
        ]):
            rows = [{"_id": k, "pair": pair} for k, pair in enumerate(pairs)]
            spec = {**SORT, "output": outputs(frame, "$pair")}
            yield f"pairs-{i}-{j}", window(spec, (i + j) % 3, rows), []
        options = {} if frame is None else {"window": frame}
        output = {"total": {"$sum": "$v", **options}, "mean": {"$avg": "$v", **options}}
        for j, values in enumerate([
            [1, Int64(2), 3, 4, 5, 0.25, None, 1, 2],
            [Decimal128("1.00"), 2, 3, 0.1, None, 4],
            [1, 2, INF, -INF, 3, 4, None], [NAN, -1, 2, 3, None],
            [Decimal128("-Infinity"), 0.5, 1, 2, Decimal128("NaN"), 3, 4, 5],
            [Int64(-(2**63)), Int64(2**63 - 1), Int64(2**63 - 1), 1, 0, 2],
            [Int64(2**55 + 3), 1.0, Int64(2**55 + 5), None, 3, 4],
            ["x", [], True, None, {}, [1], 5],
        ]):
            rows = [{"_id": k, "v": v} for k, v in enumerate(values)]
            yield f"numeric-{i}-{j}", window({**SORT, "output": output}, (i + j) % 3, rows), []

    # Ties and gaps can leave a range with no overlap with the preceding
    # frame. Mix fixed-width inputs with fractional and decimal values.
    for i, values in enumerate([
        [1, Int64(2), 3.5, -1, 2.7, 0.1, 8, 5.125, -4, -3, 9.75],
        [0.03, 0.0005, Decimal128("3.125"), 2, 7, 0.0, Int64(4), -8, 3, 2, 5],
        [1, 2, None, "abc", [2], {}, 4, 5, -3, True, 11],
        [2, INF, 3, 2, -INF, 4, 5, 1, NAN, 1, 2],
    ]):
        keys = [0, 0, 2, 2, 3, 6, 6, 10, 50, 51, 52]
        rows = [{"_id": k, "t": keys[k], "x": v, "y": (k * 11) % 7 - 3} for k, v in enumerate(values)]
        for j, frame in enumerate([
            {"range": [0, 0]}, {"range": [-2, 1]}, {"range": [1, 4]}, {"range": [-5, -1]},
            {"documents": [-2, 1]}, {"documents": [1, 3]}, {"documents": [-4, -2]},
        ]):
            output = {
                **outputs(frame, ["$x", "$y"]),
                "total": {"$sum": "$x", "window": frame},
                "mean": {"$avg": "$x", "window": frame},
                "sd": {"$stdDevPop": "$x", "window": frame},
            }
            spec = {"sortBy": {"t" if "range" in frame else "_id": 1}, "output": output}
            yield f"gaps-{i}-{j}", window(spec, (i + j) % 3, rows), []


def capture(address, client):
    setup = [{"dropDatabase": 1}, {"insert": "left", "documents": ROWS}]
    return capture_pipeline(address, client, "window_covariance_probe", setup, cases())


def window_covariance_cases(addresses, client):
    return compare_pipeline(addresses, client, capture)
