"""Deterministic $sample results and invariants for randomized selections."""
from itertools import product

from bson import BSON, Decimal128, Int64

from aggregation_replay import aggregate, capture_pipeline, compare_pipeline, run


DATABASE = "sample_probe"
DOCUMENTS = [{"_id": n, "nested": {"v": n % 3}, "wide": Int64(9007199254740993 + n)} for n in range(7)]


def sample(size):
    return {"$sample": {"size": size}}


def cases():
    for index, operand in enumerate([None, False, 1, [], {}, {"unknown": 1}, {"size": 1, "other": 1},
                                     *[{"size": s} for s in [None, False, "5", "$n", {}, [], -1, -1.2, float("-inf")]]]):
        yield f"invalid-{index}", aggregate([{"$sample": operand}], 0), []
    sizes = [-0.1, 0, 0.9, 1, 1.9, 2, 6, 7, 8, Decimal128("2.8"), Decimal128("2.5"),
             float("nan"), float("inf"), 1e40, Int64(2**63-1)]
    for (index, size), batch in product(enumerate(sizes), (0, 1, 101)):
        yield f"count-{index}-{batch}", aggregate([sample(size), {"$count": "n"}], batch), []
    for size, batch in product((7, 10), (0, 1, 101)):
        yield f"all-{size}-{batch}", aggregate([sample(size), {"$sort": {"_id": 1}}], batch), []
    divide = {"$match": {"$expr": {"$divide": [5, "$_id"]}}}
    for name, stages in [
        ("no-read", [divide, sample(0)]),
        ("read-error", [divide, sample(1)]),
        ("empty", [{"$match": {"_id": 99}}, sample(2)]),
        ("early", [{"$limit": 2}, sample(4), {"$sort": {"_id": 1}}]),
        ("late", [sample(4), {"$limit": 2}, {"$count": "n"}]),
        ("two", [sample(4), sample(3), {"$count": "n"}]),
        ("zero-union", [sample(0), {"$unionWith": "left"}]),
        ("union-zero", [{"$unionWith": ""}, sample(0)]),
        ("facet", [{"$facet": {"a": [sample(3), {"$count": "n"}], "b": [sample(0)]}}]),
        ("lookup", [{"$lookup": {"from": "left", "as": "a", "pipeline": [sample(2), {"$count": "n"}]}}]),
        ("union", [{"$unionWith": {"coll": "left", "pipeline": [sample(3), {"$count": "n"}]}}]),
        ("duplicates", [{"$unionWith": "left"}, sample(20), {"$sort": {"_id": 1}}]),
    ]:
        yield name, aggregate(stages, 1), []
    yield "missing", aggregate([sample(1)], 1, "missing"), []
    yield "stable", aggregate([sample(2), {"$count": "n"}], 1, apiVersion="1", apiStrict=True), []
    yield "documents", aggregate([{"$documents": DOCUMENTS}, sample(10), {"$sort": {"_id": 1}}], 1, 1), []


def capture(address, client):
    setup = [{"dropDatabase": 1}, {"insert": "left", "documents": DOCUMENTS}]
    return capture_pipeline(address, client, DATABASE, setup, cases())


def selections(address, client):
    # Document identity and order vary. Compare cardinality and cursor boundaries,
    # then verify each returned BSON value against the exact input bytes.
    with client(address) as connection:
        db = connection[DATABASE]
        documents = [{"_id": n, "n": n % 2, "payload": [n, {"v": n}]} for n in range(256)]
        db.large.insert_many(documents)
        result = []
        for size, batch, filtered in product((1, 5, 16, 100, 300), (0, 1, 101), (False, True)):
            pipeline = [{"$match": {"n": 1}}] if filtered else []
            outcome = run(db, aggregate([*pipeline, sample(size)], batch, "large"), [])
            assert outcome["ok"] == 1, outcome
            rows = outcome["rows"]
            assert len(rows) == min(size, 128 if filtered else 256)
            assert len(set(row["_id"] for row in rows)) == len(rows)
            for row in rows:
                assert BSON.encode(row) == BSON.encode(documents[row["_id"]])
                assert not filtered or row["n"] == 1
            result.append(outcome["batches"])
        joined = list(db.left.aggregate([{"$lookup": {"from": "large", "as": "rows", "pipeline": [sample(5)]}}]))
        assert len(joined) == len(DOCUMENTS)
        assert all(len(row["rows"]) == 5 for row in joined)
        assert len({tuple(v["_id"] for v in row["rows"]) for row in joined}) > 1
        return result


def sample_cases(addresses, client):
    count = compare_pipeline(addresses, client, capture)
    actual, reference = [selections(address, client) for address in addresses]
    assert actual == reference, (actual, reference)
    return count + len(reference) + 1
