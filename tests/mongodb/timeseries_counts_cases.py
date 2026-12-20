"""Counts sourced from bucket metadata and residual measurement counts."""
from aggregation_replay import aggregate, capture_commands, capture_pipeline, compare_pipeline
from timeseries_catalog_cases import META, TIME, STRICT
from timeseries_measurements_cases import reading
from timeseries_unpack_cases import UNPACK, BASE, bucket, compressed

DB = "timeseries_counts"
QUERIES = [{}, {"site": "first"}, {"site": "other"}, {"site": None}, {"site": "absent"},
           {"site": {"$in": ["first", "other"]}}, {"site": {"$exists": False}}, {"i": {"$lt": 4}},
           {"site": "first", "i": {"$gte": 2}}, {"n": None}, {"n": 3}]
HINTS = [{}, {"hint": {"$natural": -1}}, {"hint": {"site": 1, "at": 1}}, {"hint": "missing"}]


def commands(name):
    for i, query in enumerate(QUERIES):
        for j, hint in enumerate(HINTS):
            for k, window in enumerate([{}, {"skip": 1}, {"limit": 2}, {"limit": -3, "skip": 5}]):
                yield f"{name}-{i}-{j}-{k}", [], {"count": name, "query": query, **window, **hint}


def pipelines(name, prefix):
    count = {"$count": "n"}
    total = {"$group": {"_id": None, "n": {"$sum": 1}}}
    for i, query in enumerate(QUERIES):
        head = [*prefix, {"$match": query}]
        for j, tail in enumerate([[count], [total], [{"$group": {"_id": None, "n": {"$count": {}}}}],
                                  [{"$skip": 1}, count], [{"$limit": 2}, count],
                                  [{"$match": {"site": "first"}}, count],
                                  [{"$match": {"n": {"$gt": 2}}}, count],
                                  [count, {"$project": {"n": {"$add": ["$n", 1]}}}],
                                  [total, {"$match": {"n": {"$gte": 3}}}],
                                  [{"$group": {"_id": None, "n": {"$sum": 2}}}]]):
            for k, hint in enumerate(HINTS if j < 3 and not prefix else [{}]):
                api = STRICT if not prefix and (i + j) % 2 else {}
                yield f"{name}-pipe-{i}-{j}-{k}", aggregate(head + tail, j % 3, name, **hint, **api), []


def capture(address, client):
    records = []
    with client(address) as conn:
        conn.drop_database(DB)
        try:
            late = compressed()
            late["_id"] = bucket(2)["_id"]
            late["control"]["version"] = 3
            late["meta"] = "other"
            docs = [bucket(1), compressed(), late]
            setup = [{"insert": "old", "documents": docs}]
            records += capture_pipeline(address, client, DB, setup, pipelines("old", [{UNPACK: BASE}]))
            for j, series in enumerate([META, TIME]):
                name = f"meter{j}"
                setup = [{"create": name, "timeseries": series}]
                records += capture_pipeline(address, client, DB, setup, [
                    (name + "-empty", aggregate([{"$count": "r"}], 1, name), []),
                ])
                for k, seconds in enumerate([range(0, 24, 2), range(1, 24, 2)]):
                    docs = [reading(i, i, n=i % 5,
                                    **({} if i % 3 == 2 else {"site": "first" if i % 3 == 0 else "other"}))
                            for i in seconds]
                    records += capture_commands(address, client, DB, [
                        (f"{name}-insert{k}", [], {"insert": name, "documents": docs}),
                    ])
                records += capture_pipeline(address, client, DB, [], pipelines(name, []))
                records += capture_commands(address, client, DB, commands(name))
            return records
        finally:
            conn.drop_database(DB)


def timeseries_counts_cases(addresses, client):
    return compare_pipeline(addresses, client, capture)
