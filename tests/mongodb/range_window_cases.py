"""Numeric and UTC calendar windows, with ties, errors and one-row cursor batches."""
from datetime import datetime, timedelta

from bson import Decimal128, Int64

from aggregation_replay import aggregate, capture_pipeline, compare_pipeline
from window_cases import window

SORT = {"sortBy": {"k": 1}}


def series(keys):
    return [{"_id": i, "k": k, "p": i % 2, "v": (i % 4) - 1} for i, k in enumerate(keys)]


ROWS = series([1, 1.0, 1.5, 2, 4, 4, Int64(8), Decimal128("8.5")])
PAIRS = [["unbounded", "unbounded"], ["current", "current"], [0, 0], [0, "current"], ["current", 0],
         ["unbounded", "current"], ["unbounded", 0], ["unbounded", -1], [1, "unbounded"],
         [-2, 1], [1, 2], [-3, -1], [-20, -15], [15, 20]]


def columns(frame):
    operators = {"ids": {"$push": "$_id"}, "count": {"$count": {}}, "total": {"$sum": "$v"},
                 "first": {"$first": "$_id"}, "last": {"$last": "$_id"}, "avg": {"$avg": "$v"},
                 "largest": {"$maxN": {"input": "$_id", "n": 2}}}
    return {name: {**op, "window": frame} for name, op in operators.items()}


def single(frame, sort=SORT):
    return {**sort, "output": {"ids": {"$push": "$_id", "window": frame}}}


def cases():
    for i, bounds in enumerate([None, {}, 1, [], [0], [-1, 1, 2], ["bad", 1], ["$v", 1], [1, 0],
                                [None, 0], [False, 1], [[], 1], [{}, 1], [{"$bad": 1}, 2],
                                [{"$add": ["$v", 1]}, 3], [1.5, 0.5], [Decimal128("2.0"), 1],
                                ["current", -1], [1, "current"], [-1, 1]]):
        for j, opts in enumerate([{}, SORT]):
            yield f"bounds-{i}-{j}", window(single({"range": bounds}, opts), 1, ROWS), []
    for i, opts in enumerate([{}, {"sortBy": {}}, {"sortBy": {"k": -1}}, {"sortBy": {"k": 1, "_id": 1}}, SORT]):
        for j, extra in enumerate([{}, {"unit": 1}, {"unit": "foo"}, {"extra": True}, {"documents": [0, 1]},
                                   {"unit": "day"}, {"range": [0.5, 1], "unit": "month"}]):
            spec = single({"range": [0, 1], **extra}, opts)
            yield f"options-{i}-{j}", window(spec, 1, ROWS), []
    for i, rows in enumerate([[], [{}], series([None]), series(["a"]), series([[1], 2]), series([{}]),
                              series([False]), series([datetime(2025, 1, 1)]), series([0, 1, "a"])]):
        for j, more in enumerate([{}, {"unit": "day"}]):
            for batch in (0, 1):
                spec = single({"range": [-1, 1], **more})
                yield f"sort-value-{i}-{j}-{batch}", window(spec, batch, rows), []

    for i, bounds in enumerate(PAIRS + [[-0.5, 0.5], [Decimal128("-1.5"), 1], [{"$add": [-1, 1]}, 2],
                                       [{"$literal": -1}, "current"]]):
        frame = {"range": bounds}
        for j, options in enumerate([{}, {"partitionBy": "$p"}]):
            spec = {**SORT, **options, "output": columns(frame)}
            yield f"numeric-{i}-{j}", window(spec, 1, ROWS, apiVersion="1", apiStrict=True), []
            yield f"collection-{i}-{j}", aggregate([{"$setWindowFields": spec}], 1), []
        yield f"facet-{i}", aggregate([{"$facet": {"summary": [{"$setWindowFields": spec}]}}]), []
        for op in ("$stdDevPop", "$stdDevSamp"):
            spec = {**SORT, "output": {"d": {op: "$v", "window": frame}}}
            yield f"deviation-{i}-{op}", window(spec, 1, ROWS), []

    epoch = datetime(2024, 2, 29, 12)
    months = [datetime(2023, 2, 28), datetime(2024, 1, 31), datetime(2024, 2, 28), datetime(2024, 2, 29),
              datetime(2024, 3, 31), datetime(2024, 4, 30), datetime(2025, 2, 28), datetime(2026, 2, 28)]
    for i, unit in enumerate(["millisecond", "second", "minute", "hour", "day", "week", "month", "quarter", "year"]):
        times = months if i >= 6 else [epoch + timedelta(**{unit + "s": n}) for n in [-3, -1, 0, 0, 1, 2, 4]]
        for j, bounds in enumerate(PAIRS):
            frame = {"range": bounds, "unit": unit}
            spec = {**SORT, "output": columns(frame)}
            yield f"calendar-{unit}-{j}", window(spec, j % 3, series(times)), []
    for i, rows in enumerate([ROWS, series([1, 1, 2, 3]), series([1, 5, 7, 9])]):
        output = {"near": {"$sum": "$v", "window": {"range": [-1, 1]}},
                  "peers": {"$count": {}, "window": {"range": [0, 0]}},
                  "running": {"$sum": "$v", "window": {"documents": ["unbounded", 0]}},
                  "prior": {"$shift": {"by": -1, "output": "$_id"}}, "rank": {"$rank": {}}}
        yield f"combined-{i}", window({**SORT, "output": output}, 1, rows), []


def capture(address, client):
    setup = [{"dropDatabase": 1}, {"insert": "left", "documents": ROWS}]
    return capture_pipeline(address, client, "range_window_probe", setup, cases())


def range_window_cases(addresses, client):
    return compare_pipeline(addresses, client, capture)
