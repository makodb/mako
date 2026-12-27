"""Check missing $meta values, parse errors and random-key propagation."""
from bson import BSON

from aggregation_replay import aggregate, capture_pipeline, compare_pipeline, run


DATABASE = "metadata_probe"
META = {"$meta": "randVal"}
ROWS = [{"_id": i, "n": i, "randVal": "user field", "items": [0, 1]} for i in range(8)]


def cases():
    for i, projection in enumerate([
        {"r": META}, {"n": META}, {"r": META, "_id": 0}, {"r": META, "_id": 1},
        {"n": 1, "r": META}, {"n": 0, "r": META}, {"_id": META},
        {"r": {"$meta": "unknown"}}, {"r": {"$meta": 1}},
    ]):
        yield f"find-{i}", {"find": "left", "projection": projection, "batchSize": 1}, []
    for stage in ("$project", "$set"):
        for index, value in enumerate([None, 1, [], {}, "unknown", "", "randVal"]):
            yield f"{stage}-{index}", aggregate([{stage: {"n": {"$meta": value}}}], 1), []
        for value in ("indexKey", "textScore", "searchScore"):
            yield f"{stage}-strict-{value}", aggregate([{stage: {"r": {"$meta": value}}}], 1,
                                                      apiVersion="1", apiStrict=True), []
    yield "absent", aggregate([{"$set": {"absent": {"$type": META}}}], 1), []
    yield "sample-key-type", aggregate([{"$sample": {"size": 8}}, {"$project": {"kind": {"$type": META}}},
                                        {"$sort": {"_id": 1}}], 1), []
    yield "union-key-type", aggregate([{"$sample": {"size": 8}}, {"$unionWith": "left"},
                                       {"$project": {"kind": {"$type": META}}},
                                       {"$sort": {"_id": 1, "kind": 1}}], 1), []


def capture(address, client):
    setup = [{"dropDatabase": 1}, {"insert": "left", "documents": ROWS}]
    return capture_pipeline(address, client, DATABASE, setup, cases())


def random_metadata(address, client):
    variants = {
        "direct": [],
        "project": [{"$project": {"saved": 1, "randVal": 1}}],
        "replace": [{"$replaceWith": {"_id": "$_id", "saved": "$saved", "randVal": "$randVal"}}],
        "redact": [{"$redact": "$$DESCEND"}],
        "unwind": [{"$unwind": "$items"}],
        "lookup": [{"$lookup": {"from": "left", "localField": "n", "foreignField": "n", "as": "join"}}],
        "resort": [{"$sort": {"n": 1}}, {"$limit": 6}, {"$sort": {"score": META}}],
        "group": [{"$group": {"_id": "$n", "key": {"$first": META}, "saved": {"$first": "$saved"}}},
                  {"$sort": {"key": -1}}],
    }
    result = []
    with client(address) as connection:
        db = connection[DATABASE]
        for name, stages in variants.items():
            pipeline = [{"$sample": {"size": 8}}, {"$set": {"saved": META}}, *stages, {"$set": {"again": META}}]
            reply = run(db, aggregate(pipeline, 1, apiVersion="1", apiStrict=True), [])
            assert reply["ok"] == 1, (name, reply)
            rows = reply["rows"]
            assert len(rows) == {"unwind": 16, "resort": 6}.get(name, 8), (name, rows)
            keys = [row["saved"] for row in rows]
            assert all(type(key) is float and 0 <= key < 1 for key in keys), (name, keys)
            assert keys == sorted(keys, reverse=True), (name, keys)
            assert len(set(keys)) > 1
            for row in rows:
                if name == "group":
                    assert "again" not in row and row["saved"] == row["key"], row
                else:
                    assert row["saved"] == row["again"] and row["randVal"] == "user field", row
            result.append(reply["batches"])
    return result


def metadata_cases(addresses, client):
    count = compare_pipeline(addresses, client, capture)
    actual, reference = [random_metadata(address, client) for address in addresses]
    assert actual == reference, (actual, reference)
    return count + len(reference)
