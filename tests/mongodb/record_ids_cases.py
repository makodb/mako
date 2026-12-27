"""Physical record metadata across access paths and cursor continuations."""
from bson import Int64

from aggregation_replay import capture_pipeline, compare_pipeline

DB = "record_id_probe"
RID = {"$meta": "recordId"}
SHOW = {"showRecordId": True}
STRICT = {"apiVersion": "1", "apiStrict": True}
IDS = [51, -7, 8, 2, 40, 0, 22, -32, 91]
ROWS = [{"_id": k, "n": i, "r": "old", "a": [i, i + 2]} for i, k in enumerate(IDS)]
PROJECTIONS = [
    {}, {"n": 1}, {"r": 0}, {"_id": 0}, {"_id": 1}, {"a": {"$slice": 1}},
    {"r": RID}, {"other": RID, "r": RID}, {"r": RID, "_id": 0},
    {"n": 1, "r": RID}, {"r": RID, "a": 0}, {"r": RID, "_id": 1},
    {"_id": RID}, {"m.n": RID}, {"m": {"v": RID, "type": {"$type": RID}}},
    {"t": {"$type": RID}, "v": {"$add": [RID, 10]}},
    {"rid": {"$concat": ["id-", {"$toString": RID}]}},
    {"$recordId": 1}, {"$recordId": 0}, {"$recordId": RID},
    {"$recordId": {"$literal": "foo"}}, {"$recordId.x": RID},
]


def setup():
    yield {"create": "cap", "capped": True, "size": 4096, "max": 6}
    for name in ("plain", "cap", "ix", "modified", "wild"):
        yield {"insert": name, "documents": ROWS}
    yield {"createIndexes": "ix", "indexes": [
        {"name": "by_n", "key": {"n": -1}}, {"name": "by_a", "key": {"a": 1}}]}
    yield {"createIndexes": "wild", "indexes": [{"name": "w", "key": {"$**": 1}}]}
    yield {"update": "modified", "updates": [
        {"q": {"_id": 2}, "u": {"$set": {"b": "changed"}}},
        {"q": {"_id": 8}, "u": {"n": 32}},
        {"q": {"_id": 99}, "u": {"$set": {"n": 9}}, "upsert": True}]}
    yield {"delete": "modified", "deletes": [{"q": {"_id": 40}, "limit": 1}]}
    yield {"insert": "modified", "documents": [{"_id": 40, "n": -4}]}
    yield {"cloneCollectionAsCapped": "modified", "toCollection": "clone", "size": 8192}
    yield {"create": "view", "viewOn": "plain", "pipeline": []}


def cases():
    for name in ("plain", "cap", "modified", "clone", "ix"):
        for i, opts in enumerate([
            {}, {"hint": "_id_"}, {"hint": {"$natural": -1}}, {"sort": {"n": -1}},
            {"filter": {"_id": 8}}, {"sort": {"_id": 1}, "batchSize": 2},
        ]):
            for j, spec in enumerate(PROJECTIONS):
                for k, extra in enumerate([{}, SHOW] if j >= 6 else [SHOW]):
                    yield f"project-{name}-{i}-{j}-{k}", {
                        "find": name, "projection": spec, **extra, **opts}, []
    for name in ("plain", "ix", "cap"):
        for i, filt in enumerate([
            {}, {"n": {"$gt": 1}}, {"a": 3}, {"_id": {"$eq": 40}},
            {"_id": {"$in": [51, 8, -7]}}, {"_id": {"$gt": 2}},
            {"$or": [{"_id": 40}, {"_id": {"$lt": 2}}]},
        ]):
            for j, opts in enumerate([
                {}, {"sort": {"n": -1}}, {"sort": {"_id": -1}}, {"hint": {"$natural": 1}},
                {"hint": "_id_"}, {"sort": {"n": 1}, "skip": 1, "limit": 3},
                *([{"hint": "by_n"}, {"hint": "by_a"}] if name == "ix" else []),
            ]):
                for b in [0, 2]:
                    yield f"page-{name}-{i}-{j}-{b}", {
                        "find": name, "filter": filt, **SHOW, **opts, "batchSize": b}, []
    for i, opts in enumerate([
        {"hint": "w", "filter": {"n": {"$gt": 1}}},
        {"hint": {"$**": 1}, "filter": {"a": 3}, "sort": {"_id": 1}},
        {"hint": "w", "filter": {"a": 3}, "batchSize": 1},
    ]):
        yield f"wild-{i}", {"find": "wild", **opts, **SHOW, "projection": {"r": RID}}, []
    for name in ("plain", "missing", "view"):
        for i, v in enumerate([True, False, 1, Int64(1), 0.0, "s", {}, [], None]):
            for j, opts in enumerate([{}, STRICT, {"returnKey": True}, {"batchSize": 0}]):
                yield f"flag-{name}-{i}-{j}", {"find": name, "showRecordId": v, **opts}, []
    for i, opts in enumerate([{}, STRICT, {"hint": "_id_"}]):
        yield f"strict-{i}", {"find": "plain", "projection": {"m": RID}, **opts}, []


def capture(address, client):
    with client(address) as conn:
        conn.drop_database(DB)
    try:
        return capture_pipeline(address, client, DB, list(setup()), cases())
    finally:
        with client(address) as conn:
            conn.drop_database(DB)


def record_ids_cases(addresses, client):
    return compare_pipeline(addresses, client, capture)
