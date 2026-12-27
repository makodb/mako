"""Clustered primary scans, secondary ties, projections and cursor resumes."""
from aggregation_replay import aggregate, capture_pipeline, compare_pipeline
from clustered_collections_cases import KEY, CLUSTER, NAMED
from collation_indexes_cases import SIMPLE, WEAK
from collation_views_cases import locale

DB = "clustered_reads"
KEYS = [9, 8, 6, 2, 5, 1, 0, -1, 0.75, -3.5, "Zulu", "a", "b", "É", False, None, {"cat": 1}]
INDEX = {"key": {"k": 1}, "name": "category"}
DOCS = [{"_id": k, "n": i + 1, "k": i % 3, "x": [i % 3, 2]} for i, k in enumerate(KEYS)]
META = {"_id": 1, "rid": {"$meta": "recordId"}, "idx": {"$meta": "indexKey"}}


def cases(name):
    filters = [{}, {"_id": 8}, {"_id": {"$eq": 1}}, {"_id": {"$in": [9, 5, 8]}},
               {"_id": {"$gte": 2, "$lt": 8}}, {"_id": {"$ne": None}}, {"_id": "A"}, {"k": 1}]
    for i, hint in enumerate([None, KEY, "_id_", "tenant", {"$natural": -1}, {"$natural": 1},
                              "category", {"k": 1}, {"_id": -1}, "missing"]):
        opts = {"hint": hint} if hint else {}
        for j, query in enumerate(filters):
            base = {"find": name, "filter": query, "batchSize": 2, **opts}
            for k, extra in enumerate([{}, {"returnKey": True}, {"projection": META}, {"showRecordId": True}]):
                yield f"scan-{name}-{i}-{j}-{k}", {**base, **extra}, []
            pipeline = [{"$match": query}, {"$project": META}]
            yield f"aggregate-{name}-{i}-{j}", aggregate(pipeline, 1, name, **opts), []
        for j, sort in enumerate([{"_id": 1}, {"_id": -1}, {"n": -1}, {"k": 1}, {"k": -1}, {"$natural": -1}]):
            for k, opt in enumerate([{}, {"projection": META}, {"returnKey": True}]):
                yield f"sort-{name}-{i}-{j}-{k}", {"find": name, "sort": sort, "batchSize": 2, **opts, **opt}, []
            if "$natural" not in sort:
                yield f"sorted-{name}-{i}-{j}", aggregate([{"$sort": sort}, {"$project": META}], 1, name, **opts), []
        if i < 7:
            for j, loc in enumerate([SIMPLE, WEAK]):
                for k, predicate in enumerate([{}, {"_id": "a"}, {"_id": "A"}, {"_id": {"$gt": "B"}}]):
                    yield f"locale-{name}-{i}-{j}-{k}", {"find": name, "filter": predicate, "projection": META,
                                                         "collation": loc, **opts}, []
    for i, hint in enumerate(["category", "multikey", KEY, {"$natural": -1}]):
        command = {"find": name, "hint": hint, "batchSize": 1, "projection": META}
        for k, steps in enumerate([[], [{"reIndex": name}], [{"delete": name, "deletes": [{"q": {"_id": 6}, "limit": 1}]}],
                                   [{"insert": name, "documents": [DOCS[2]]}]]):
            yield f"page-{name}-{i}-{k}", command, steps


def capture(address, client):
    with client(address) as conn:
        conn.drop_database(DB)
        try:
            records = []
            for i, (spec, loc) in enumerate([(CLUSTER, None), (NAMED, WEAK)]):
                name = f"c{i}"
                setup = [{"create": name, "clusteredIndex": spec, **locale(loc)},
                         {"createIndexes": name, "indexes": [INDEX]},
                         {"insert": name, "documents": DOCS},
                         {"createIndexes": name, "indexes": [{"key": {"x": 1}, "name": "multikey"}]}]
                records += capture_pipeline(address, client, DB, setup, cases(name))
            return records
        finally:
            conn.drop_database(DB)


def clustered_reads_cases(addresses, client):
    return compare_pipeline(addresses, client, capture)
