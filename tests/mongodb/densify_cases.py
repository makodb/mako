"""Reference grids, partition keys, dates and paged failures for $densify."""
from datetime import datetime, timedelta

from bson import Decimal128, Int64, MaxKey, MinKey, ObjectId, Timestamp

from aggregation_replay import aggregate, capture_pipeline, compare_pipeline

START = datetime(2024, 1, 31, 12, 10, 1, 123000)
END = datetime(2024, 6, 1)
ROWS = [{"_id": i, "p": p, "t": t} for i, (p, t) in enumerate([
    ("b", 4), ("a", 1), ("b", 6), ("a", 3), ("b", 1), ("d", None), ("c", 2)])]
# MongoDB emits remaining partitions in unspecified order at end of input.
BY_KEY = {"$sort": {"p": 1, "t": 1, "_id": 1}}


def spec(bounds="full", step=1, fields=None, field="t", **options):
    result = {"field": field, "range": {"bounds": bounds, "step": step, **options}}
    if fields is not None:
        result["partitionByFields"] = fields
    return result


def pipeline(options, rows=(), batch=1, tail=(), **api):
    return aggregate([{"$documents": list(rows)}, {"$densify": options}, *tail], batch, 1, **api)


def series(values):
    return [{"_id": i, "t": t} for i, t in enumerate(values)]


def cases():
    base = spec()
    for i, operand in enumerate([
        None, 1, True, "t", [], {}, {"extra": 1}, {"field": "t"}, {"field": 1}, {"field": None},
        {"range": 42}, {"range": {}}, {"range": {"step": 1}}, {"range": {"bounds": 2}},
        {"range": {"other": 1}}, {"field": "t", "range": None}, {"range": base["range"]},
        {**base, "extra": 1}, {**base, "field": None}, {**base, "range": []},
        *[spec(field=f) for f in ("", "$t", "t.$f", ".f", "x.", "x..y", "t.$id", "p.0", "_id")],
        *[spec(fields=p) for p in [True, "t", {}, [], [1], ["p", 2], [None], ["$p"], [""],
                                   ["p", "t"], ["t", "t"], ["p", "p"], ["x..y"], ["t.x"], ["tt"]]],
    ]):
        yield f"syntax-{i}", pipeline(operand, apiVersion="1", apiStrict=True), []

    for key, values in {
        "bounds": [None, 1, 2.0, True, {}, "", "all", "partition", [], [1], [1, 2, 3], [2, 1],
                   [None, 1], [1, None], [1.0, 2], [1, Int64(2)], ["z", "a"], ["a", "b"],
                   [True, True], [END, START], [1, START], [START, 1], [START, END], [1, "hi"]],
        "step": [None, {}, [], False, -1, 0, -0.0, "1", float("nan"), float("inf"), Decimal128("-0")],
        "unit": [None, 2, False, {}, "", "Day", "milliseconds", "minute", "year"],
        "extra": [None, 4],
    }.items():
        for i, value in enumerate(values):
            yield f"parse-{key}-{i}", pipeline({**base, "range": {**base["range"], key: value}}), []

    for i, (bounds, step, unit) in enumerate([
        ([1, 4], 1.0, "year"), ([1, 3], 1, "bad"), ([], 2, "bad"), ([START, END], 1.5, "day"),
        ("partition", 1.5, "year"), ("full", 0.5, "second"), ("full", 0, "bad"), ("bad", 0, "bad"),
        ("full", Decimal128("0.5"), "day"), ([1, 2], 1.5, "day"), ("full", float("inf"), "year"),
        ("partition", 1, "bad"), ([START, END], 1, "bad"), ([1, 1], 1, "day"),
    ]):
        yield f"precedence-{i}", pipeline(spec(bounds, step, unit=unit)), []
    for i, values in enumerate([
        [], [None], [1, 2, None], [4, 2, 1, 8], [0, 1, 1, 3, 3, 3, 4], [-2, 0, 3], [1], [8],
        [1, 1.5, 4.0], [1.0, 2, 5], [Decimal128("1.0"), 2, 4], [1, Int64(2), 5],
        [1, 2.0, 2, 4.0], [-1, 0, 3.1], [0, 0, 4], [1.25, 1.3, 3.0, 4.75],
    ]):
        for j, step in enumerate([1, 2, Int64(1), 1.0, 0.9, Decimal128("1.00"), Decimal128("1.5")]):
            yield f"full-{i}-{j}", pipeline(spec(step=step), series(values), (i + j) % 4), []
        for j, bounds in enumerate(([0, 6], [2, 2], [2, 3], [-1, 5], [6, 9], [-5, -2])):
            for step in (1, 2):
                yield f"explicit-{i}-{j}-{step}", pipeline(spec(bounds, step), series(values), i % 3), []

    for i, (bounds, step) in enumerate([
        ([Int64(0), Int64(5)], Int64(2)), ([0.0, 3.0], 0.3),
        ([Decimal128("-0.50"), Decimal128("3.1")], Decimal128("0.75")),
        ([Int64(2**53), Int64(2**53 + 4)], Int64(1)),
        ([Int64(2**31 - 2), Int64(2**31 + 3)], Int64(1)),
    ]):
        for j, docs in enumerate([[], [{}], series([1, 4]), series([None, 0, 2.0, 4])]):
            yield f"types-{i}-{j}", pipeline(spec(bounds, step), docs, j), []

    for i, value in enumerate([None, 4, True, [], [1], {}, {"v": 1}, "bad", START, Timestamp(1, 2),
                               MinKey(), MaxKey(), ObjectId("0123456789abcdef01234567")]):
        for j, options in enumerate([base, spec([1, 4]), spec(unit="year")]):
            docs = series([1, 2, 4, value])
            yield f"mixed-{i}-{j}", pipeline(options, docs, i % 3), []
            yield f"only-{i}-{j}", pipeline(options, [{}, {"t": value}], 1), []

    for i, (unit, stride) in enumerate([
        ("millisecond", timedelta(milliseconds=5)), ("second", timedelta(seconds=5)),
        ("minute", timedelta(minutes=5)), ("hour", timedelta(hours=5)), ("day", timedelta(days=5)),
        ("week", timedelta(weeks=5)), ("month", timedelta(days=122)), ("quarter", timedelta(days=400)),
        ("year", timedelta(days=1462)),
    ]):
        for j, step in enumerate([1, 2, 2.0, Int64(2), Decimal128("2.00")]):
            for k, bounds in enumerate(["full", [START, START + stride], [START, START]]):
                docs = series([START + stride, START, START + stride / 2])
                yield f"dates-{unit}-{j}-{k}", pipeline(spec(bounds, step, unit=unit), docs, (i + j) % 3), []
        yield f"dates-empty-{unit}", pipeline(spec([START, START + stride], unit=unit)), []
    for i, pairs in enumerate([
        ([1, 6], [4]), ([1, 6], [3]), ([1, 6], [4, 5]), ([1, 6], [3, 4]), ([1, 6], [4, 4]),
        ([1, 6], [6]), ([1, 6], [2, 6]), ([1, 7], [2, 6]), ([1, 7], [3, 5]), ([1, 7], [5, 7]),
        ([1, 7], [6, 7]), ([1, 3], [6, 11]), ([1], [4, 7]), ([0, 4], [0, 5]),
    ]):
        docs = [{"p": p, "t": t, "x": 1} for p, values in enumerate(pairs) for t in values]
        for j, bounds in enumerate(["full", "partition", [0, 8]]):
            tail = [BY_KEY] if j == 2 else []
            yield f"shared-{i}-{j}", pipeline(spec(bounds, 2, ["p"]), docs, 1, tail), []
    for i, bounds in enumerate(["full", "partition", [0, 7], [2, 7], [4, 4], [6, 9], [3, 4], [-2, 0]]):
        for step in (1, 2, 3):
            opts = spec(bounds, step, ["p"])
            stages = [{"$densify": opts}, BY_KEY]
            yield f"store-{i}-{step}", aggregate(stages, step), []
            yield f"strict-{i}-{step}", pipeline(opts, ROWS, step, [BY_KEY], apiVersion="1", apiStrict=True), []
            yield f"facet-{i}-{step}", aggregate([{"$facet": {"grids": stages}}]), []
            yield f"absent-{i}-{step}", aggregate(stages, 1, "unknown"), []
        for j, fields in enumerate([["p", "p"], ["p", "q"], ["p.k"], ["t.k"], ["_id"], ["missing"]]):
            yield f"partition-{i}-{j}", pipeline(spec(bounds, 1, fields), ROWS, 1, [BY_KEY]), []
    for i, (field, parts, docs) in enumerate([
        ("s.t", ["s.p"], [{"s": {"p": 1, "t": 0, "v": 4}}, {"s": {"p": 1, "t": 4}}]),
        ("s.t", ["s"], [{"s": {"p": 1, "t": 4}}]), ("s.t", ["s"], [{"s": 2}]),
        ("s", ["s.x"], [{"s": 3}]), ("s.t", [], [{"s": [{"t": 4}]}]),
        ("t", ["p.x", "h"], [{"p": [{"x": "z"}], "t": 3}]), ("t", ["p.x"], [{"p": 2, "t": 3}]),
        ("t", ["p", "h"], [{"h": 2, "p": 4, "t": 2}]), ("t", ["p", "h"], [{"h": 2, "t": 2}]),
        ("t", ["h", "p"], [{"p": 4, "h": 2, "t": 2}]), ("t", ["p", "h"], [{"h": 2, "p": None, "t": 2}]),
        ("t", ["p"], [{"p": [2], "t": 3}]), ("t", ["s", "s.x"], [{"s": {"x": 3, "k": 4}, "t": 2}]),
        ("t", ["s.x", "s"], [{"s": {"x": 3, "k": 4}, "t": 2}]), ("t", ["s.x"], [{"t": 2}]),
        ("s.t", ["s.p"], [{"s": {"p": "a", "t": 1}}, {"s": {"p": "a", "t": 4}}]),
        ("s.t", ["s.p"], [{"s": {"t": 1}}, {"s": {"t": 4}}]),
    ]):
        for j, bounds in enumerate(["full", "partition", [1, 4]]):
            yield f"paths-{i}-{j}", pipeline(spec(bounds, 1, parts, field), docs, 1), []

    for i, rows in enumerate([[], [{}], series([4]), series([1, 3])]):
        for limit in (1, 2, 5):
            opts = spec([0, 2**31 - 1])
            yield f"limited-{i}-{limit}", pipeline(opts, rows, 1, [{"$limit": limit}]), []

    for i, values in enumerate([
        [float("nan")], [1, float("nan")], [float("-inf"), 1], [2, float("inf")],
        [float("inf")], [1e24], [1e24, 1.1e24], [Int64(2**63 - 2), Int64(2**63 - 1)],
        [Decimal128("Infinity")], [Decimal128("NaN"), 1], [2**31 - 1, Int64(2**31 + 2)],
        [Int64(2**53), Int64(2**53 + 4)], [-0.0, 3.0], [0, None, 1.0, 3, 5.0],
    ]):
        for j, (bounds, fields) in enumerate([("full", []), ("full", ["p"]), ("partition", ["p"]),
                                               ([0, 4], [])]):
            yield f"limits-{i}-{j}", pipeline(spec(bounds, 1, fields), series(values), 2, [{"$limit": 7}]), []

    for i, (lo, hi, step) in enumerate([
        (0.1, 1.2, 0.3), (0.2, 1.2, 0.67), (-0.1, 1.0, 0.4), (-0.3, 1.2, 0.1),
        (-2**31, -2**31 + 3, 1), (Int64(-2**63), Int64(-2**63 + 4), Int64(1)),
        (Decimal128("-1.2"), Decimal128("4.23"), Decimal128("1.00")),
        (0.0, 2.0, float("inf")), (0.0, float("inf"), 0.5),
    ]):
        for j, values in enumerate([[], [lo], [hi], [0.3], [0.3, 0.5, 1], [0, 1, 2, 3]]):
            yield f"round-{i}-{j}", pipeline(spec([lo, hi], step), series(values), 1, [{"$limit": 8}]), []
    for i, date in enumerate([datetime(2024, 3, 31), datetime(2024, 3, 30), datetime(2024, 5, 31),
                              datetime(2024, 2, 29), datetime(2023, 3, 31)]):
        for j, days in enumerate([[], [-7], [0], [2], [92], [7, 10], [0, 7, 95], [-7, 7, 92]]):
            options = spec([date, date + timedelta(days=93)], 1, unit="month")
            docs = series([date + timedelta(days=n) for n in days])
            yield f"calendar-{i}-{j}", pipeline(options, docs, 1), []
    for i, (bounds, fields) in enumerate([
        ("full", []), ("full", ["p"]), ("partition", ["p"]), ([START, END], []),
        ([START, END], ["p"]), ([START, START], []),
    ]):
        for j, docs in enumerate([[], [{}], series([START]), series([END]), series([START, END])]):
            for unit in ("year", "second"):
                options = spec(bounds, Int64(2**60), fields, unit=unit)
                yield f"overflow-{i}-{j}-{unit}", pipeline(options, docs, 1), []

    for i, (bounds, step, parts, field) in enumerate([
        ("bad", -1, ["p"], "$t"), ("bad", 1, ["$p"], "t"), ("partition", 1, [], "$t"),
        ("full", 0, ["t"], "t"), ("full", -1, ["$p"], "t"), ("partition", 1, ["t", "$p"], "t"),
        ("bad", 1, ["t"], "t"), ("partition", 0, ["p", "p"], "t"), ("full", 1, ["$p"], "$t"),
        ([1, 1], 1, ["t"], "t"), ([4, 1], 1, ["t"], "t"), ("partition", 1, [None], "t"),
    ]):
        yield f"invalid-{i}", pipeline(spec(bounds, step, parts, field)), []
    yield "project-count", aggregate([{"$densify": base}, {"$count": "n"}]), []
    yield "post-fill", aggregate([{"$densify": base}, {"$fill": {"sortBy": {"t": 1},
                                 "output": {"p": {"method": "locf"}}}}]), []
    yield "lookup", aggregate([{"$match": {"_id": 1}}, {"$lookup": {
        "from": "left", "pipeline": [{"$densify": base}], "as": "grid"}}]), []


def capture(address, client):
    setup = [{"dropDatabase": 1}, {"insert": "left", "documents": ROWS}]
    return capture_pipeline(address, client, "densify_cases", setup, cases())


def densify_cases(addresses, client):
    return compare_pipeline(addresses, client, capture)


def resource_cases():
    # Count on the server to exercise the actual cap without transferring
    # half a million documents or storing them in the replay fixtures.
    count = {"$count": "n"}
    for n in (500000, 500001):
        yield f"cap-{n}", pipeline(spec([0, n]), tail=[count]), []
    yield "cap-real", pipeline(spec([0, 500001]), [{"t": 0}], tail=[count]), []
    for n in (500001, 500002):
        yield f"cutoff-{n}", pipeline(spec([0, 600000]), tail=[{"$limit": n}, count]), []


def densify_resources(addresses, client):
    def capture_resources(address, connect):
        def slow_client(endpoint):
            return connect(endpoint, socketTimeoutMS=300000)

        return capture_pipeline(address, slow_client, "densify_resources", [], resource_cases())

    return compare_pipeline(addresses, client, capture_resources)
