"""Index, sort and record metadata in projections, expressions and key-only reads."""
from aggregation_replay import capture_pipeline, compare_pipeline
from record_ids_cases import RID, SHOW, STRICT
from return_keys_cases import KEYS, setup

DB = "read_metadata_probe"
INDEX = {"$meta": "indexKey"}
SORT = {"$meta": "sortKey"}


def cases():
    for name in ("plain", "simple", "compound"):
        for i, hint in enumerate([{}, {"hint": "_id_"}, {"hint": {"$natural": 1}},
                                  *([{"hint": "w"}] if name != "plain" else [])]):
            for j, q in enumerate([{}, {"_id": 1}, {"_id": {"$eq": 1}}, {"_id": {"$gt": 13}},
                                   {"a": 3}, {"a": {"$in": [1, 3]}}]):
                for k, options in enumerate([
                    {}, SHOW, {"sort": {"_id": -1}}, {"sort": {"b": 1, "_id": -1}},
                    {"sort": {"n": 1}, "limit": 4}, {"sort": {"a": -1}, "skip": 1},
                ]):
                    for p, spec in enumerate([
                        {"ik": INDEX}, {"ik": INDEX, "r": RID, "_id": 1},
                        {"a": 1, "ik": INDEX, "sk": SORT, "r": RID},
                    ]):
                        yield f"select-{name}-{i}-{j}-{k}-{p}", {
                            "find": name, "filter": q, "projection": spec, "batchSize": 3, **hint, **options
                        }, []
    for name, key in KEYS.items():
        field = next(iter(key)) if name != "wild" else "a"
        for i, condition in enumerate([1, 3, {"$gte": 1}, {"$in": [1, 3]}, {"$exists": True}]):
            for j, sort in enumerate([{"_id": -1}, {field: 1}, {"n": 1, "b": -1}]):
                for k, spec in enumerate([
                    {"n": 1, "ik": INDEX, "sk": SORT, "r": RID},
                    {"m.idx": INDEX, "m.sort": SORT},
                    {"indexKind": {"$type": INDEX}, "sortKind": {"$type": SORT},
                     "keys": {"$objectToArray": INDEX}, "length": {"$size": SORT}},
                    {"sk": SORT, "ik": INDEX, "a": 0},
                ]):
                    yield f"keys-{name}-{i}-{j}-{k}", {
                        "find": name, "filter": {field: condition}, "hint": "w", "sort": sort,
                        "batchSize": 2, "projection": spec
                    }, []
    for name in ["plain", "simple", "compound", "wild", "missing"]:
        for i, p in enumerate([
            {"ik": INDEX}, {"sk": SORT}, {"v": {"$type": INDEX}}, {"v": {"$type": SORT}},
            {"m": RID, "outer": {"k": INDEX, "s": SORT}}, {"a": 1, "x": {"$literal": SORT}},
        ]):
            for j, opts in enumerate([{}, STRICT, {"sort": {"$natural": 1}}, {"sort": {"n": 1}},
                                       {"sort": {"n": 1}, **STRICT}, {"sort": {}}]):
                yield f"validation-{name}-{i}-{j}", {
                    "find": name, "projection": p, "limit": 2, **opts
                }, []
    for name in ["plain", "simple", "compound"]:
        for i, hint in enumerate([{}, {"hint": "_id_"}, {"hint": {"$natural": 1}},
                                  *([{"hint": "w"}] if name != "plain" else [])]):
            for j, sort in enumerate([{"n": 1}, {"_id": -1}, {"b": 1, "_id": 1}, {"a": -1}]):
                for k, spec in enumerate([
                    {"sk": SORT}, {"sk": SORT, "name": 1, "s": SORT, "r": RID, "ik": INDEX},
                    {"meta.order": SORT}, {"size": {"$size": SORT}},
                    {"sk": SORT, "_id": 0},
                ]):
                    yield f"return-{name}-{i}-{j}-{k}", {
                        "find": name, "filter": {"a": 3}, "sort": sort, **hint, "projection": spec,
                        "returnKey": True, "batchSize": 2,
                    }, []


def capture(address, client):
    with client(address) as conn:
        conn.drop_database(DB)
    try:
        return capture_pipeline(address, client, DB, list(setup()), cases())
    finally:
        with client(address) as conn:
            conn.drop_database(DB)


def find_metadata_cases(addresses, client):
    return compare_pipeline(addresses, client, capture)
