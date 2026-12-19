"""Read plans for count with actual keys, documents, skips and limit stops."""
from bson import MaxKey, MinKey
from aggregation_replay import capture_commands, compare_pipeline
from clustered_collections_cases import NAMED
from clustered_reads_cases import DOCS, INDEX
from collation_indexes_cases import SIMPLE, WEAK
from text_explain_cases import normalize

DB = "explain_counts"
QUERIES = [
    {}, {"n": 1}, {"n": {"$gte": 7}}, {"_id": 2}, {"_id": 300}, {"_id": "a"},
    {"_id": None}, {"_id": {"$eq": 2}}, {"_id": {"$in": [6]}}, {"_id": {"$lt": 5}},
    {"_id": {"$gte": 1, "$lt": 8}}, {"_id": {"$gt": 20}},
    {"_id": {"$gt": MinKey()}}, {"_id": {"$lt": MaxKey()}}, {"_id": {"$gte": "a"}},
    {"_id": {"$gt": False}}, {"_id": {"$ne": 2}}, {"_id": {"$in": [2, 5, 6]}},
    {"_id": {"$gt": 2}, "n": {"$lte": 5}}, {"k": 1}, {"k": {"$lte": 1}},
    {"k": {"$gt": 0, "$lte": 2}}, {"k": {"$in": [1, 2]}}, {"k": {"$ne": 1}},
    {"k": 1, "n": 5}, {"k": 0, "n": {"$lte": 10}}, {"k": {"$in": []}},
    {"_id": {"$lt": 3, "$gte": 5}}, {"$and": [{"n": 16}, {"k": 2}]},
]
SCHEMAS = [
    ("absent", None, False, []),
    ("empty", {}, False, []),
    ("plain", {}, True, []),
    ("indexed", {}, True, [INDEX]),
    ("keyed", {"clusteredIndex": NAMED}, True, []),
    ("mixed", {"clusteredIndex": NAMED}, True, [INDEX]),
]


def prepare(name, options, populated, indexes):
    if options is None:
        return
    yield {"create": name, **options}
    if populated:
        yield {"insert": name, "documents": DOCS}
    if indexes:
        yield {"createIndexes": name, "indexes": indexes}


def requests():
    for i, query in enumerate(QUERIES):
        for j, options in enumerate([{}, {"skip": 1}, {"limit": 1}, {"skip": 2, "limit": -3}, {"skip": 100}]):
            yield f"filter-{i}-{j}", {"query": query, **options}
    for i, hint in enumerate(["_id_", "tenant", {"_id": 1}, {"$natural": 1}, {"$natural": -1},
                              {"k": 1}, "category", "absent"]):
        for j, query in enumerate([{}, {"_id": 1}, {"k": 2}, {"k": {"$gte": 1}}, {"n": 2}]):
            for k, options in enumerate([{}, {"limit": 2, "skip": 1}]):
                yield f"hint-{i}-{j}-{k}", {"query": query, "hint": hint, **options}
    for i, fields in enumerate([{}, {"query": None}, {"limit": 0}, {"skip": 0}, {"limit": "bad"},
                                {"skip": -1}, {"skip": 1.9}, {"limit": 2.25}, {"extra": 1},
                                {"query": {"$invalid": 1}}, {"query": []}, {"query": 3},
                                {"writeConcern": {"w": 1}}, {"hint": {"$natural": 0}},
                                {"maxTimeMS": "x"}, {"skip": "x"}, {"hint": None}, {"limit": None},
                                {"readConcern": False}, {"writeConcern": "x"}, {"mirrored": 3}, {"collation": {"locale": "not-a-locale"}}]):
        yield f"fields-{i}", fields


def index_cases():
    for i, key in enumerate([{"k": -1}, {"k": 1, "n": -1}, {"x": 1}, {"n": 1, "k": 1},
                             {"k": 1, "n": 1}, {"k": -1, "n": -1}]):
        field = next(iter(key))
        name = f"idx{i}"
        setup = list(prepare(name, {}, True, [{"name": "by", "key": key}]))
        for j, query in enumerate([{}, {field: 1}, {field: {"$gt": 1}}, {field: {"$lt": 2}},
                                   {field: {"$in": [0, 1]}}, {field: {"$gte": 1, "$lte": 3}},
                                   {"n": 2, "k": 1}, {"k": 1, "n": {"$gt": 5}}, {"k": {"$lte": 1}, "n": 4}]):
            for k, extra in enumerate([{}, {"skip": 3, "limit": -2}, {"skip": 20}, {"limit": 1}]):
                body = {"count": name, "hint": "by", "query": query, **extra}
                yield f"index-{i}-{j}-{k}", setup, {"explain": body, "verbosity": "executionStats"}
                setup = []
                if field == "x":
                    yield f"trials-{i}-{j}-{k}", [], {"explain": body, "verbosity": "allPlansExecution"}
    for i, opts in enumerate([{}, {"collation": WEAK}, {"clusteredIndex": NAMED, "collation": WEAK}]):
        name = f"lang{i}"
        setup = list(prepare(name, opts, True, [INDEX]))
        for j, query in enumerate([{}, {"_id": 2}, {"_id": "a"}, {"_id": {"$eq": "a"}},
                                   {"_id": {"$gt": "a"}}, {"_id": {"$lt": "b"}},
                                   {"_id": {"$gte": 1}}, {"k": 1}, {"k": {"$gte": 1}}, {"n": 3}]):
            for k, extra in enumerate([{}, {"collation": WEAK}, {"collation": SIMPLE}]):
                body = {"count": name, "query": query, **extra}
                yield f"locale-{i}-{j}-{k}", setup, {"explain": body, "verbosity": "executionStats"}
                setup = []


def cases():
    yield from index_cases()
    for schema in SCHEMAS:
        name = schema[0]
        setup = list(prepare(*schema))
        for i, (label, fields) in enumerate(requests()):
            query = {"count": name, **fields}
            mode = "allPlansExecution" if i % 2 else "executionStats"
            yield f"{name}-{label}", setup, {"explain": query, "verbosity": mode}
            setup = []
            if i % 4 == 0:
                yield f"{name}-plan-{label}", [], {"explain": query, "verbosity": "queryPlanner"}


def capture(address, client):
    with client(address) as conn:
        conn.drop_database(DB)
        try:
            return capture_commands(address, client, DB, cases(), normalize)
        finally:
            conn.drop_database(DB)


def explain_count_cases(addresses, client):
    return compare_pipeline(addresses, client, capture)
