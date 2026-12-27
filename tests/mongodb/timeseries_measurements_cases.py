"""Measurement validation, bucket boundaries and logical cursor execution."""
from datetime import datetime, timedelta

from bson import Binary, Decimal128, Int64, ObjectId, Timestamp

from aggregation_replay import aggregate, capture_commands, capture_pipeline, compare_pipeline
from timeseries_catalog_cases import BUCKET, TIME, META, SPAN, ROUND, STRICT
from timeseries_unpack_cases import START

DB = "timeseries_measurements"
COLUMNS = ("at", "site", "_id", "i", "n", "v", "extra")
LOGICAL = {"$replaceWith": {k: "$" + k for k in COLUMNS}}
PHYSICAL = {"$replaceWith": {
    "oid": {"$toDate": "$_id"}, "version": "$control.version", "size": "$control.count",
    "site": "$meta", "min": {k: "$control.min." + k for k in COLUMNS},
    "max": {k: "$control.max." + k for k in COLUMNS},
    "types": {k: {"$type": "$data." + k} for k in COLUMNS},
}}


def reading(i, seconds=0, **options):
    return {"_id": i, "at": START + timedelta(seconds=seconds), "i": i, **options}


def events(offsets, start=0, **options):
    return [reading(j + start, seconds, **options) for j, seconds in enumerate(offsets)]


def samples():
    yield "ticks", TIME, [events([10, 2, 8, 4]), events([-1, 5], 4), events([90, 90], 6)]
    yield "interval", TIME, [events([0, 3500, 3600, -1, 7000, 60, 3601])]
    yield "backwards", TIME, [events([500, 300, 0, 20, -600])]
    yield "many", META, [events([0, 400, 5000]), events([15, 16], 3), events([6000], 5)]
    yield "intervals", {**META, "granularity": "minutes"}, [events([0, 60, 10, 86400, 86399, -3600])]
    yield "days", {**TIME, "granularity": "hours"}, [events([0, 90, 2592000, 2592005, 0, 5])]
    yield "custom", {**META, SPAN: 30, ROUND: 30}, [events([0, 20, 30, 60, -10, 1, 59, 29])]
    yield "dates", TIME, [[{"_id": i, "i": i, "at": datetime(year, 1, 1, 0, 0, 9)}
                          for i, year in enumerate([1900, 1969, 1970, 2038, 2106, 2150])]]
    yield "sparse", META, [[reading(0, n=None, extra=5), reading(1, v=3), reading(2, n=None),
                             reading(3, v=67.9, extra=Int64(99)), reading(4, extra=Decimal128("22.2"))]]
    yield "schema", META, [[reading(i, v=v) for i, v in enumerate([
        1, "s", 3, 4, None, 7, None, True, False, [1, 2], [3, 1, 5], [None, 4], [], [1, 4],
        {"a": 1, "b": 2}, {"b": 1, "a": 4}, {"a": "abc"},
    ])]]
    yield "meta", META, [[reading(0)] + [reading(i + 1, site=m) for i, m in enumerate([
        None, 1, Int64(1), 1.0, False, "", "north", "north", {"c": 3, "a": 1}, {"a": 1, "c": 3},
        ["x", {"z": "s", "b": [1, 2]}], ["x", {"b": [1, 2], "z": "s"}], None,
    ])]]
    yield "ids", META, [[{"at": START, "i": 0}] + [
        {"at": START, "i": i + 1, "_id": value} for i, value in enumerate([
            7, 7, None, [1, 2], {"$x": 1}, Timestamp(0, 0), ObjectId("123400ff123400ff123400ff"),
        ])
    ]]
    for j, values in enumerate([
        [1, Int64(2), 3.0, Decimal128("-35"), Decimal128("7.60")],
        ["a", "aa", "a\0b", "a\0", "long text" * 8, "abcdefghijklmnop", "qrst", ""],
        [Binary(b"123"), Binary(b"456"), Binary(b"x", 128), Binary(b"A" * 20)],
        [ObjectId(f"6600000{i}12345678aa0000{i:02x}") for i in range(6)],
        [Timestamp(0, 0), Timestamp(42, 9), Timestamp(45, 2), Timestamp(45, 2)],
        [0.0, -0.0, 0.1, 0.23, 0.0001, 4.4, -1.9754, 1e100],
        [True, False, None, {}, [], True], [START + timedelta(milliseconds=x) for x in [4, 13, 1, -5, -4, 2]],
    ]):
        yield f"typed{j}", META, [[reading(i, i, v=v, site="south") for i, v in enumerate(values)]]


def inspect(name, label, large=False):
    physical = BUCKET + name
    for i, (source, pipe) in enumerate([
        (physical, [PHYSICAL, {"$sort": {"min.i": 1}}]),
        (physical, [{"$group": {"_id": "$control.version", "rows": {"$sum": "$control.count"},
                                "buckets": {"$sum": 1}}}, {"$sort": {"_id": 1}}]),
        (name, [{"$count": "total"}]),
        (name, [{"$sort": {"i": 1}}, LOGICAL, {"$limit": 17}]),
        (name, [{"$project": {"_id": 0, "i": 1}}, {"$limit": 25}]),
        (name, [{"$match": {"at": {"$gte": START}}}, {"$sort": {"i": -1}}, {"$limit": 3}, LOGICAL]),
        (name, [{"$group": {"_id": None, "min": {"$min": "$at"}, "max": {"$max": "$at"},
                            "sum": {"$sum": "$i"}}}]),
    ]):
        api = STRICT if i % 2 else {}
        yield f"{label}-aggregate-{i}", aggregate(pipe, i % 3, source, **api), []
    for i, options in enumerate([
        {"sort": {"i": 1}}, {"sort": {"i": -1}, "skip": 1, "limit": 2},
        {"filter": {"i": {"$gte": 2}}, "sort": {"i": 1}},
        {"filter": {"at": {"$lt": START}}, "sort": {"i": 1}},
        {"sort": {"at": 1, "i": -1}}, {"sort": {"at": -1, "i": 1}, "skip": 1, "limit": -2},
    ]):
        cmd = {"find": name, "projection": {"i": 1, "_id": 0}, "batchSize": i % 3, **options}
        if large:
            cmd["limit"] = 7
        yield f"{label}-find-{i}", cmd, []


def counts(name, label):
    for i, query in enumerate([{}, {"i": {"$gt": 2}}, {"at": {"$gte": START}}, {"site": None}, {"i": 2}]):
        for j, opts in enumerate([{}, {"skip": 1, "limit": 2}, STRICT]):
            yield f"{label}-count-{i}-{j}", [], {"count": name, "query": query, **opts}
    yield label + "-buckets", [], {"count": BUCKET + name}
    yield label + "-distinct", [], {"distinct": name, "key": "i", "query": {"i": 2}}


def invalid_cases():
    invalid = [{}, {"_id": 1}, {"site": START}]
    invalid += [{"at": v} for v in [None, True, 0, Int64(42), 1.0, "2025-01-01", Timestamp(3, 4),
                                     ObjectId("abcdef120000000000000000"), [START], {"v": START}]]
    for i, options in enumerate([{}, {"ordered": False}, {"bypassDocumentValidation": True},
                                 {"ordered": False, "bypassDocumentValidation": True}, STRICT]):
        name = f"errors{i}"
        setup = [{"create": name, "timeseries": META}]
        docs = [reading(1), *invalid, reading(2), {}, reading(3)]
        yield name, setup, {"insert": name, "documents": docs, **options}
        yield name + "-count", [], {"count": name}


def capture(address, client):
    with client(address) as conn:
        conn.drop_database(DB)
        try:
            records = capture_commands(address, client, DB, invalid_cases())
            for name, series, batches in samples():
                setup = [{"create": name, "timeseries": series}]
                for j, docs in enumerate(batches):
                    label = f"{name}-{j}"
                    cmd = {"insert": name, "documents": docs, **(STRICT if j % 2 else {})}
                    records += capture_commands(address, client, DB, [(label + "-insert", setup, cmd)])
                    setup = []
                    records += capture_pipeline(address, client, DB, [], inspect(name, label))
                records += capture_commands(address, client, DB, counts(name, name))
            name = "rollover"
            records += capture_commands(address, client, DB, [
                (name, [{"create": name, "timeseries": META}], {"insert": name, "documents": [
                    reading(i, i, site=2) for i in range(1003)]}),
            ])
            records += capture_pipeline(address, client, DB, [], inspect(name, name, large=True))
            return records
        finally:
            conn.drop_database(DB)


def timeseries_measurements_cases(addresses, client):
    return compare_pipeline(addresses, client, capture)
