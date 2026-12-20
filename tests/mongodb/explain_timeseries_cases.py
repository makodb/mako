"""Physical time-series plans for expanded find and aggregate commands."""
from datetime import datetime, timedelta

from aggregation_replay import aggregate, capture_commands, compare_pipeline
from explain_groups_cases import normalize as plan
from timeseries_catalog_cases import BUCKET, META, TIME, SPAN, ROUND
from timeseries_measurements_cases import START, reading

DB = "explain_timeseries"
NAME = "meter"


def normalize(db, spec, result):
    if "explainVersion" not in result:
        return
    original = result["command"]
    assert "$db" not in original and original["aggregate"] == BUCKET + NAME
    result["command"] = {**original, "$db": db.name}
    plan(db, {"explain": original, "verbosity": spec["verbosity"]}, result)
    # MongoDB can emit either permutation of these independent event
    # predicates. Keep the client command and planner order unchanged.
    for stage in result.get("stages", []):
        unpack = stage.get("$_internalUnpackBucket", {})
        branches = unpack.get("eventFilter", {}).get("$or", [])
        branches.sort(key=lambda term: next(iter(term)))
    result["command"] = original


def queries():
    yield from [{}, {"site": 1}, {"site": 9}, {"site": {"$gt": 0}}, {"site": {"$ne": 1}},
                {"site": {"$in": [0, 1]}}, {"site": {"$exists": True}}, {"site.k": 3},
                {"site": {"$type": "number"}}, {"site": None}, {"site": {"k": 1}}]
    yield from [{"_id": 2}, {"n": 3}, {"n": 19}, {"n": {"$gt": 4}}, {"n": {"$gte": 1}},
                {"n": {"$lt": 4}}, {"n": {"$lte": 1}}, {"n": {"$ne": 0}}, {"n": None},
                {"n": {"$in": [1, 4]}}, {"n": {"$nin": [1, 3]}}, {"n": {"$exists": True}},
                {"n": {"$exists": False}}, {"n": {"$gte": 1, "$lte": 5}}, {"site": 1, "n": 3},
                {"site": 1, "n": {"$gt": 4}}, {"site": 9, "n": 0}, {"i": 0, "n": {"$lte": 3}},
                {"$or": [{"n": 1}, {"i": 2}]}, {"$or": [{"site": 1}, {"n": 7}]}]


def setup(options, data=True):
    commands = [{"dropDatabase": 1}, {"create": NAME, "timeseries": options}]
    if data:
        commands.append({"insert": NAME, "documents": [reading(i, i, site=i % 2, n=i) for i in range(8)]})
    return commands


def date_queries():
    when = START + timedelta(seconds=3)
    mid = when + timedelta(milliseconds=517)
    for date in [when, mid, datetime(1970, 1, 1), datetime(1960, 2, 1), datetime(2150, 1, 1)]:
        for op in ("$eq", "$gt", "$gte", "$lt", "$lte"):
            yield {"at": {op: date}}
    yield from [{"at": {"$gte": START, "$lt": mid}}, {"at": {"$in": [when, mid]}},
                {"at": {"$ne": mid}}, {"at": {"$exists": True}},
                {"at": {"$not": {"$gte": when}}}, {"site": 1, "at": {"$lt": mid}},
                {"n": 1, "at": {"$gt": when}}, {"at": when, "n": 1},
                {"$or": [{"at": when}, {"n": 3}]}]


def cases(group, options, data=True):
    changes = setup(options, data)
    if data == "extended":
        changes.append({"insert": NAME, "documents": [
            reading(9, at=datetime(1960, 2, 1), site=0, n=9),
            reading(10, at=datetime(2200, 1, 1), site=1, n=10)]})
    inputs = list(queries()) if data != "extended" else [{}]
    if data:
        inputs.extend(date_queries())
    for i, query in enumerate(inputs):
        for kind, body in [("find", {"find": NAME, "filter": query}),
                           ("agg", aggregate([{"$match": query}], 101, NAME))]:
            for lv in ("executionStats", "queryPlanner", "allPlansExecution"):
                yield f"{group}-{kind}{i}-{lv}", changes, {"explain": body, "verbosity": lv}
                changes = []


def capture(address, client):
    groups = [(TIME, True), (META, True), (META, False), ({**META, SPAN: 60, ROUND: 60}, True),
              (META, "extended")]
    records = []
    with client(address) as conn:
        try:
            for i, (opts, data) in enumerate(groups):
                records.extend(capture_commands(address, client, DB, cases(f"g{i}", opts, data),
                                                normalize, independent_setups=True))
        finally:
            conn.drop_database(DB)
    return records


def explain_timeseries_cases(addresses, client):
    return compare_pipeline(addresses, client, capture)
