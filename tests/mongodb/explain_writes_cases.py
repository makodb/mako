"""Single-statement write plans must leave every document unchanged."""
from aggregation_replay import capture_commands, compare_pipeline
from clustered_reads_cases import DOCS
from explain_count_cases import SCHEMAS, prepare
from explain_trials_cases import LEVELS
from text_explain_cases import normalize

DB = "explain_writes"
INC = {"$inc": {"n": 1}}
QUERIES = [
    {}, {"n": 5}, {"n": 999}, {"n": {"$gte": 5}}, {"_id": 2}, {"_id": 999}, {"_id": None},
    {"_id": "a"}, {"_id": {"$eq": 2}}, {"_id": {"$in": [1, 5, 6]}},
    {"_id": {"$gt": 2}}, {"_id": {"$gte": 1, "$lt": 8}}, {"_id": 2, "n": 4},
    {"k": 1}, {"k": {"$gte": 1}}, {"k": {"$in": [1, 2]}}, {"k": 0, "n": {"$gte": 10}},
    {"k": {"$in": []}}, {"x": 2},
]


def update(name, query, value=INC, **options):
    return {"update": name, "updates": [{"q": query, "u": value, **options}]}


def delete(name, query, limit=0, **options):
    return {"delete": name, "deletes": [{"q": query, "limit": limit, **options}]}


def modify(name, query, value=INC, **options):
    change = {"remove": True} if value is None else {"update": value}
    return {"findAndModify": name, "query": query, **change, **options}


def requests(name):
    for i, q in enumerate(QUERIES):
        for j, body in enumerate([
            delete(name, q), delete(name, q, 1), update(name, q),
            update(name, q, multi=True), modify(name, q), modify(name, q, None),
        ]):
            yield f"query-{i}-{j}", body
    for i, q in enumerate([{"_id": 2}, {"_id": 999}, {"n": 9}, {"k": 0}, {"k": 999}]):
        for j, body in enumerate([
            update(name, q, upsert=True), update(name, q, multi=True, upsert=True),
            modify(name, q, upsert=True), modify(name, q, upsert=True, new=True),
            modify(name, q, fields={"_id": 0, "n": 1}), modify(name, q, None, fields={"n": 1}),
            update(name, q, {"$inc": {"n": 0}}), update(name, q, {"$set": {"n": 4}}),
            update(name, q, [{"$set": {"n": {"$add": ["$n", 1]}}}]),
            update(name, q, {"$set": {"x.$[e]": 11}}, arrayFilters=[{"e": {"$gt": 1}}]),
        ]):
            yield f"modify-{i}-{j}", body


def cases():
    for schema in SCHEMAS:
        name = schema[0]
        setup = list(prepare(*schema))
        for i, (label, body) in enumerate(requests(name)):
            for level in ["executionStats", "queryPlanner" if i % 2 else "allPlansExecution"]:
                yield f"{name}-{label}-{level}", setup, {"explain": body, "verbosity": level}
                setup = []
        yield f"{name}-count", [], {"count": name}
        for field in ["_id", "n", "k", "x"]:
            yield f"{name}-unchanged-{field}", [], {"distinct": name, "key": field}


def capture(address, client):
    with client(address) as conn:
        conn.drop_database(DB)
        try:
            records = capture_commands(address, client, DB, cases(), normalize)
            db = conn[DB]
            assert set(db.list_collection_names()) == {schema[0] for schema in SCHEMAS if schema[1] is not None}
            for name, _, populated, _ in SCHEMAS:
                found = list(db[name].find({}).sort("n", 1))
                assert found == (DOCS if populated else []), (name, found)
            return records
        finally:
            conn.drop_database(DB)


def explain_writes_cases(addresses, client):
    return compare_pipeline(addresses, client, capture)
