"""Legacy and compressed buckets, cursor continuations, projection and filters."""
from datetime import datetime, timedelta

from bson import Binary, Int64, ObjectId

from aggregation_replay import aggregate, capture_pipeline, compare_pipeline
from timeseries_catalog_cases import META, TIME, SPAN, STRICT

DB = "timeseries_unpack"
UNPACK = "$_internalUnpackBucket"
BASE = {**META, SPAN: 3600}
START = datetime(2025, 2, 15, 0, 9, 34, 567000)


def bucket(i):
    start = START + timedelta(minutes=i)
    times = {str(j): start + timedelta(seconds=j) for j in range(4)}
    return {
        "_id": ObjectId(f"{1000 + i:024x}"),
        "control": {"version": 1, "min": {"at": start}, "max": {"at": times["3"]}},
        "meta": "first" if not i else "other",
        "data": {"_id": {str(j): i + j for j in range(4)}, "at": times,
                 "n": {"0": 1, "2": 3, "3": None}, "z": {"1": False, "3": True}},
    }


def compressed():
    # Column bytes from a MongoDB 8.0.38 bucket, including a sparse column.
    doc = bucket(0)
    doc["control"].update(version=2, count=4)
    doc["data"] = {k: Binary(bytes.fromhex(v), 7) for k, v in {
        "_id": "100000000000802c0000020020000000",
        "at": "0900676cf00695010000800c7d00000000000000",
        "n": "80fdffffffffffffff10000200000080feffffffffffffff00",
        "z": "080000802c0000010020000000",
    }.items()}
    return doc


def malformed():
    yield from [None, True, [], 1, {}, TIME, META, {SPAN: 2}, {**BASE, "other": False},
                {**BASE, "include": [], "exclude": []}]
    for name in ("timeField", "metaField", SPAN, "include", "exclude", "computedMetaProjFields",
                 "assumeNoMixedSchemaData", "usesExtendedRange", "eventFilter", "wholeBucketFilter",
                 "includeMinTimeAsMetadata", "includeMaxTimeAsMetadata", "fixedBuckets", "sbeCompatible"):
        for value in (None, 1.5, "x\0", []):
            yield {**BASE, name: value}
    for item in ([1], ["a.b"], ["x\0"], [True], ["at", 1]):
        for option in ("include", "exclude", "computedMetaProjFields"):
            yield {**BASE, option: item}
    for value in (0, -1, Int64(3600)):
        yield {**BASE, SPAN: value}


def read_cases(source):
    tail = {"$replaceWith": {k: "$" + k for k in ("at", "site", "_id", "n", "z")}}
    for i, options in enumerate([
        {}, {"include": []}, {"include": ["at", "site"]}, {"exclude": ["at", "_id", "site"]},
        {"include": ["_id"]}, {"exclude": ["site"]}, {"exclude": ["n"]},
        {"eventFilter": {"n": {"$gt": 2}}}, {"eventFilter": {"_id": 1}, "include": ["n"]},
        {"wholeBucketFilter": {"meta": "first"}, "eventFilter": {"n": 3}},
        {"computedMetaProjFields": ["_id"]}, {"computedMetaProjFields": ["n"]},
        {"fixedBuckets": True, "usesExtendedRange": False}, {"metaField": "sensor"},
        {"metaField": "a.b"}, {"metaField": "at"}, {"timeField": "other"},
    ]):
        for j, api in enumerate([{}, STRICT]):
            pipe = [{UNPACK: {**BASE, **options}}, tail]
            yield f"{source}-options-{i}-{j}", aggregate(pipe, [1, 0][j], source, **api), []
    for i, pipeline in enumerate([
        [{UNPACK: BASE}], [{"$count": "rows"}],
        [{"$match": {"site": "first"}}, {"$limit": 2}, tail],
        [{"$skip": 2}, {"$limit": 3}, tail],
        [{"$group": {"_id": "$site", "n": {"$sum": "$n"}}}, {"$sort": {"_id": 1}}],
        [{"$project": {"_id": 0, "at": 1}}],
    ]):
        yield f"{source}-pipe-{i}", aggregate([{UNPACK: BASE}, *pipeline], 1, source), []
    yield source + "-unexpected-meta", aggregate([{UNPACK: {**TIME, SPAN: 3600}}], 2, source), []


def capture(address, client):
    with client(address) as conn:
        conn.drop_database(DB)
        try:
            records = capture_pipeline(address, client, DB, [], (
                (f"syntax-{i}", aggregate([{UNPACK: spec}], 0), [])
                for i, spec in enumerate(malformed())
            ))
            for source, docs in (("legacy", [bucket(0), bucket(1)]), ("compressed", [compressed()])):
                records += capture_pipeline(address, client, DB, [{"insert": source, "documents": docs}],
                                            read_cases(source))
            for i, override in enumerate([
                {"control": {}}, {"control": {"version": 10}}, {"data": {}}, {"data": {"at": {}}},
                {"data": {"at": 1}}, {"data": {"other": {}}},
            ]):
                name = f"broken_{i}"
                records += capture_pipeline(address, client, DB, [
                    {"insert": name, "documents": [{**bucket(i), **override}]},
                ], [(name, aggregate([{UNPACK: BASE}], 1, name), [])])
            return records
        finally:
            conn.drop_database(DB)


def timeseries_unpack_cases(addresses, client):
    return compare_pipeline(addresses, client, capture)
