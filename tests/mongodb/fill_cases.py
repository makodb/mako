"""Ordered BSON and cursor traces for $fill values, carry-forward and interpolation."""
from datetime import datetime, timedelta

from bson import Decimal128, Int64

from aggregation_replay import aggregate, capture_pipeline, compare_pipeline

VAL = {"value": 8}
LOCF = {"method": "locf"}
LINEAR = {"method": "linear"}
SORT = {"sortBy": {"_id": 1}}
ROWS = [
    {"_id": 4, "p": "b", "v": 7, "w": 8},
    {"_id": 1, "p": "a", "w": None},
    {"_id": 3, "p": "b", "v": None, "w": 2},
    {"_id": 2, "p": "a", "v": 4},
    {"_id": 5, "p": "a", "v": None, "w": None},
    {"_id": 9, "p": "b", "v": 3, "w": 18},
]


def listing(spec, rows=ROWS, batch=101, tail=(), **options):
    return aggregate([{"$documents": rows}, {"$fill": spec}, *tail], batch, 1, **options)


def cases():
    carry = {"output": {"v": LOCF}}
    value = {"output": {"v": VAL}}
    for i, spec in enumerate([
        None, "bad", [], 1, {}, {"a": 1}, {"output": None}, {"output": []},
        {"output": {}}, {"sortBy": 1}, {"partitionByFields": 1},
        {"partitionByFields": ["p", 2]}, {"partitionByFields": [None], **carry},
        {"partitionByFields": ["$p"], **value}, {"partitionByFields": [""], **carry},
        {"partitionBy": "$p", "partitionByFields": ["p"], **carry},
        *[{"partitionBy": v, **carry} for v in (None, 1, False, [], {"$bad": 1})],
        *[{"output": {"v": v}} for v in (1, [], None, {}, {"unknown": 0}, {"method": 0},
            {"method": "bad"}, {"method": None}, {**LOCF, **VAL}, {"value": {"$bad": 0}},
            {"method": "linear", "other": 1})],
        {"sortBy": {"p": 2}, **value}, {"sortBy": {"p": 2}, **carry},
        {"sortBy": {"p": 1, "_id": 1}, "output": {"v": LINEAR}},
    ]):
        yield f"parse-{i}", listing(spec), []
    for i, part in enumerate([
        {}, {"partitionBy": "$p"}, {"partitionByFields": ["p"]},
        {"partitionByFields": ["p", "w"]}, {"partitionBy": {"key": "$p"}},
        {"partitionByFields": []}, {"partitionByFields": ["p", "p"]},
    ]):
        for j, sort in enumerate([{}, SORT, {"sortBy": {"_id": -1}}, {"sortBy": {"p": 1, "_id": -1}}]):
            for k, output in enumerate([
                {"v": VAL}, {"v": LOCF}, {"v": LINEAR}, {"v": LINEAR, "w": LINEAR},
                {"v": LOCF, "w": {"value": "$v"}}, {"w": {"value": "$v"}, "v": LINEAR},
                {"v": LINEAR, "w": LOCF}, {"w": LOCF, "v": LOCF},
            ]):
                spec = {**part, **sort, "output": output}
                yield f"methods-{i}-{j}-{k}", listing(spec, batch=(0, 1, 101)[(i + j + k) % 3]), []
    for i, v in enumerate([None, "$missing", "$$REMOVE", True, {"$add": ["$_id", 1]}, "$p", [1, 2]]):
        yield f"value-{i}", listing({"output": {"v": {"value": v}}}), []
    for method in (LOCF, LINEAR, VAL):
        spec = {**SORT, "output": {"v": method}}
        for strict in (False, True):
            yield f"api-{method}-{strict}", listing(spec, apiVersion="1", apiStrict=strict), []
        for i, tail in enumerate([
            [{"$skip": 1}, {"$limit": 2}], [{"$count": "count"}],
            [{"$group": {"_id": "$p", "v": {"$push": "$v"}}}, {"$sort": {"_id": 1}}],
            [{"$match": {"v": {"$gt": 4}}}, {"$project": {"p": 1, "v": 1}}],
        ]):
            yield f"tail-{method}-{i}", listing(spec, batch=1, tail=tail), []
        yield f"collection-{method}", aggregate([{"$sort": {"_id": 1}}, {"$fill": spec}], 1), []
        yield f"facet-{method}", aggregate([{"$sort": {"_id": 1}}, {"$facet": {"rows": [{"$fill": spec}]}}]), []
    linear = {**SORT, "output": {"v": LINEAR}}
    for i, pair in enumerate([(1, 8), (1.75, -3.5), (Int64(9), 3), (Decimal128("1.2"), Decimal128("6.0")),
                              (None, 2), (1, None), (None, None)]):
        for dates in (False, True):
            rows = [{"_id": datetime(2020, 1, 1) + timedelta(seconds=n) if dates else n}
                    for n in (0, 1, 2, 4, 6)]
            rows[0]["v"], rows[-1]["v"] = pair
            yield f"numbers-{i}-{dates}", listing(linear, rows, 1), []
    for i, rows in enumerate([
        [], [{"_id": 1}], [{"_id": 1, "v": "bad"}], [{"_id": "x", "v": 1}],
        [{"_id": 1, "v": 1}, {"_id": 1, "v": 2}], [{"_id": 1}, {"_id": 1}],
        [{"_id": 1, "v": 1}, {"_id": 2}, {"_id": 3, "v": 3}, {"_id": 3, "v": 4}],
        [{"_id": 1, "v": 7}, {"_id": 2}, {"_id": 3, "v": "bad"}],
    ]):
        for batch in (0, 1, 101):
            yield f"linear-{i}-{batch}", listing(linear, rows, batch), []
    for i, rows in enumerate([
        [{"k": {"v": 3}}, {}, {"k": {"v": None}}],
        [{"k": {"v": "x"}}, {"k": 1}, {"k": None}],
        [{"k": {"v": [1, 2]}}, {"k": {"v": False}}, {"k": {"v": 0}}, {}],
    ]):
        yield f"dotted-{i}", listing({"output": {"k.v": LOCF}}, rows), []

    for i, spec in enumerate([
        {"partitionByFields": None, **carry}, {"partitionBy": {"$bad": 1}, **value},
        {"partitionBy": "$p", "partitionByFields": [], **carry},
        {"output": {"$x": LOCF}}, {"sortBy": None, "output": {"v": LINEAR}},
        {"sortBy": {"missing": 1}, "output": {"v": LINEAR}},
        *[{"sortBy": {"p": v}, **carry} for v in (2, 1.5, -1.5, "abc", False, 0.5, None)],
    ]):
        yield f"edge-{i}", listing(spec), []
    for i, part in enumerate(({"partitionBy": "$p"}, {"partitionByFields": ["p"]})):
        yield f"partition-array-{i}", listing({**part, **carry}, [
            {"_id": 1, "p": [1], "v": 11}, {"_id": 2, "p": [1]}]), []
    for i, rows in enumerate([
        [{"_id": 1, "v": 1}, {"_id": datetime(2020, 1, 1), "v": 4}],
        [{"_id": 1, "v": 1}, {"_id": [2]}],
        [{"_id": 1, "v": 1}, {"_id": None}],
        [{"_id": 1, "v": 1}, {"_id": 2}, {"_id": 3, "v": 1}],
    ]):
        yield f"sort-types-{i}", listing(linear, rows, 1), []


def capture(address, client):
    setup = [{"dropDatabase": 1}, {"insert": "left", "documents": ROWS}]
    return capture_pipeline(address, client, "fill_probe", setup, cases())


def fill_cases(addresses, client):
    return compare_pipeline(addresses, client, capture)
