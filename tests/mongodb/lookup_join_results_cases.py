"""Ordered native join results across BSON keys, access paths and batches."""
from bson import Decimal128, Int64, Regex
from aggregation_replay import aggregate, capture_pipeline, compare_pipeline
from explain_lookup_cases import lookup
from explain_count_cases import NAMED, WEAK
from lookup_equality_cases import documents

DB = "lookup_join_results"
WIDE = "Éclair" * 201
EXTRA = [
    [2, 1], [2, 0, 2, 1], [2, Int64(2), Decimal128("2")], [None, 2, 2],
    [Regex("a"), "a"], [Regex("^x"), Regex("a")], ["a", "A", "á"], ["a", []],
    "A", "a", "à", "Résumé", "resume", ["resume", "a"], "x", "x1", WIDE,
    [[1, 2], [1]], [[1], [1], None], [1, 2, [1, 2]], {"a": {"b": "á"}},
    [2] * 258 + [1], 0.0, -0.0, Decimal128("-0.0"), Decimal128("NaN"),
]
ROWS = documents() + [{"_id": 100 + i, "key": value, "a": {"b": value}}
                      for i, value in enumerate(EXTRA)]
RIGHT = [{"_id": i, "key": i % 3, "a": {"b": i % 3}} for i in range(8)] + [
    {"_id": 20, "key": None}, {"_id": 21}, {"_id": 22, "key": "a"},
    {"_id": 23, "key": "A"}, {"_id": 24, "key": "Résumé"}, {"_id": 25, "key": WIDE},
]
SHOW = {"$project": {"ids": "$joined._id"}}
SORTED = {"$project": {"ids": {"$sortArray": {"input": "$joined._id", "sortBy": 1}}}}


def setup(source, coll, right, cluster, index):
    yield {"insert": source, "documents": ROWS}
    yield {"create": coll, **({"clusteredIndex": NAMED} if cluster else {})}
    yield {"insert": coll, "documents": right}
    if index:
        yield {"createIndexes": coll, "indexes": [index]}


def cases(source, coll, cluster, index):
    for i, (outer, inner) in enumerate([
        ("key", "key"), ("key", "a.b"), ("a.b", "key"), ("a.b", "a.b"),
        ("key", "_id"), ("_id", "key"), ("absent", "key"), ("absent", "_id"),
    ]):
        for j, options in enumerate([{}, {"allowDiskUse": False}, {"collation": WEAK}]):
            stage = lookup(coll, local=outer, key=inner)
            # MongoDB can visit distinct local keys in either order on an
            # indexed join. Sort inside the query only for those probes.
            indexed = ((inner == "_id" and not cluster)
                       or (index and inner in index["key"]))
            show = SORTED if indexed and outer in ("key", "a.b") else SHOW
            for batch in (0, 7, 101):
                yield f"{source}-read-{i}-{j}-{batch}", aggregate([stage, show], batch, source, **options), []
    for i, local in enumerate(["key", "a.b", "missing"]):
        join = lookup(coll, local=local, key="key")
        for j, pipe in enumerate([
            [join, lookup(coll, local="joined._id", key="_id"), SORTED],
            [join, lookup(coll, local="joined.key", key="key"), SORTED],
            [join, {"$group": {"_id": {"$size": "$joined"}, "n": {"$sum": 1}}},
             {"$sort": {"_id": 1}}],
        ]):
            yield f"{source}-chain-{i}-{j}", aggregate(pipe, 1, source), []


def capture(address, client):
    records = []
    with client(address) as conn:
        conn.drop_database(DB)
        try:
            for i, (right, cluster, index) in enumerate([
                (RIGHT, False, None), (ROWS, False, None), (RIGHT, True, None),
                (RIGHT, False, {"name": "x", "key": {"key": 1}}),
                (RIGHT, False, {"name": "x", "key": {"key": -1}}),
                (RIGHT, False, {"name": "x", "key": {"key": 1}, "collation": WEAK}),
                (ROWS, False, {"name": "x", "key": {"key": 1}}),
                (ROWS, False, {"name": "x", "key": {"a.b": 1}}),
            ]):
                source, coll = f"outer{i}", f"foreign{i}"
                edits = list(setup(source, coll, right, cluster, index))
                group = capture_pipeline(address, client, DB, edits, cases(source, coll, cluster, index))
                records.extend([{"freshStore": True, **group[0]}, *group[1:]])
        finally:
            conn.drop_database(DB)
    return records


def lookup_join_results_cases(addresses, client):
    return compare_pipeline(addresses, client, capture)
