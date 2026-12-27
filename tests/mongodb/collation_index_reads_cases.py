"""Matching and mismatched collations with ordered, hashed and wildcard scans."""
from bson import Regex

from aggregation_replay import aggregate, capture_commands, capture_pipeline, compare_pipeline
from collation_indexes_cases import SIMPLE, WEAK, index
from validate_cases import normalize as normalize_validate

DB = "collation_index_reads"
NUMERIC = {"locale": "en", "numericOrdering": True}
TURKISH = {"locale": "tr", "strength": 2}
WORDS = [
    "A", "Z", "x2", "a", "á", "aB", "a1", "x1", "x10", "a2", "x02", "A1", "x20",
    "X10", "aa", "A2", "Æ", "a10", "i", "İ", "I", "ı", "ä", "å", "z", "Å",
]
KINDS = [
    ("weak", {"a": 1}, WEAK, {}), ("descending", {"a": -1}, TURKISH, {}),
    ("number", {"a": 1, "_id": -1}, NUMERIC, {}), ("hash", {"a": "hashed"}, WEAK, {}),
    ("wild", {"$**": 1}, WEAK, {}), ("partial", {"a": 1}, WEAK, {"partialFilterExpression": {"m": "y"}}),
    ("array", {"a": 1}, WEAK, {}), ("object", {"a": 1}, WEAK, {}),
]
FILTERS = [
    {"a": "a"}, {"a": {"$gt": "a", "$lt": "z"}}, {"a": {"$gte": "x2"}},
    {"a": {"$in": ["a", "A", "a1", "i", "x2"]}}, {"a": {"$nin": ["I", "á"]}},
    {"a": Regex("^a")}, {"a": Regex("^x", "i")}, {"a": {"$in": [Regex("^A"), "x2"]}},
    {"a": "I"}, {"a": {"$ne": "a"}}, {"a": {"$lt": "x2"}},
    {"$or": [{"a": "a"}, {"a": "i"}]}, {"a": {"$exists": True}},
]


def rows(kind):
    for i, word in enumerate(WORDS):
        if kind == "array":
            value = [word, WORDS[(i + 3) % len(WORDS)]]
        elif kind == "object":
            value = {"text": word, "values": [word, word]}
        else:
            value = word
        yield {"_id": i, "a": value, "m": ["Y", "y", "n"][i % 3]}


def setup():
    for name, key, spec, opts in KINDS:
        yield {"insert": name, "documents": list(rows(name))}
        yield index(name, key, collation=spec, **opts)


def requests():
    for name, _, spec, options in KINDS:
        filters = FILTERS
        if name == "object":
            filters = [{"a": {"text": x, "values": [x, x]}} for x in ["a", "I", "x2", "no"]]
            filters += [{"a": {"$gt": filters[0]["a"]}}, {"a.text": "A"}]
        for i, collation in enumerate([spec, SIMPLE, {"locale": "sv", "strength": 1}]):
            for j, q in enumerate(filters):
                query = {**q, **options.get("partialFilterExpression", {})}
                args = {"collation": collation}
                for k, opts in enumerate([args, {**args, "hint": "x"}]):
                    yield f"{name}-{i}-{j}-{k}", name, query, opts


def reads():
    for tag, name, query, opts in requests():
        yield f"find-{tag}", {"find": name, "filter": query, "sort": {"_id": 1},
                              "projection": {"_id": 1}, "batchSize": 4, **opts}, []
    for name, _, spec, options in KINDS:
        if name == "wild":
            continue
        for i, locale in enumerate([spec, SIMPLE]):
            for j, sort in enumerate([{"a": 1}, {"a": -1}, {"a": 1, "_id": 1}]):
                match = options.get("partialFilterExpression", {})
                opts = {"hint": "x", "collation": locale}
                yield f"order-{name}-{i}-{j}", {"find": name, "filter": match, "sort": sort,
                      "projection": {"_id": 1}, "batchSize": 5, **opts}, []
                yield f"agg-{name}-{i}-{j}", aggregate(
                    [{"$match": match}, {"$sort": sort}, {"$project": {"_id": 1}}], 5, name, **opts), []


def commands():
    for tag, name, query, opts in requests():
        yield f"count-{tag}", [], {"count": name, "query": query, **opts}
    for name, _, spec, options in KINDS:
        for i, locale in enumerate([spec, SIMPLE]):
            for j, query in enumerate([{}, {"a": "a"}, {"a": {"$gte": "i"}}]):
                yield f"distinct-{name}-{i}-{j}", [], {
                    "distinct": name, "key": "a", "collation": locale,
                    "query": {**query, **options.get("partialFilterExpression", {})},
                }
        yield f"validate-{name}", [], {"validate": name}


def capture(address, client):
    with client(address) as conn:
        conn.drop_database(DB)
    try:
        records = capture_pipeline(address, client, DB, list(setup()), reads())
        return records + capture_commands(address, client, DB, commands(), normalize=normalize_validate)
    finally:
        with client(address) as conn:
            conn.drop_database(DB)


def collation_index_reads_cases(addresses, client):
    return compare_pipeline(addresses, client, capture)
